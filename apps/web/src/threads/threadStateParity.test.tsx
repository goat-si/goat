// @vitest-environment jsdom
import { act, createElement, Fragment, useLayoutEffect } from "react";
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
        getState: () => ({
          listen: () => () => {},
          scroll: 0,
          scrollLength: 0,
          contentLength: 0,
          isAtEnd: true,
        }),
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
          props.renderItem({ item, index }) as React.ReactNode,
        ),
      ),
      typeof props.ListFooterComponent === "function"
        ? createElement(props.ListFooterComponent as React.ComponentType)
        : (props.ListFooterComponent as React.ReactNode) ?? null,
    );
  },
}));
import { BotChat } from "../app/BotChat.tsx";
import { AgentDetail } from "../agents/AgentDetail.tsx";
import type { AgentEntry } from "../agents/model.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { workerThreads } from "../host/cardSelectors.ts";
import { HostClient } from "../host/client.ts";
import { line as makeLine } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { BotRowData, HostState } from "../host/store.ts";
import { emptyState } from "../host/store.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { knowLocalNode } from "../test/localFleet.ts";
import type { MachineRef } from "@goat2/contracts-rs";
import { deriveStopAgentsTargetsForChildren } from "../composer/threadComposerBanners.ts";
import {
  V1I18n,
  V1ThreadComposerBannerStack,
  pendingBackgroundWorkHoldsTurn,
} from "../surfaces.ts";
import { V1AgentsDetailsSection, ThreadSidebarList } from "../surfaces.threads.ts";
import type { ClientFrame, HostFrame, LogLine, ThreadCard } from "../host/wire.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { hostProviderPort } from "../providers/hostProviderPort.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { ThreadColumn } from "./ThreadMode.tsx";
import { clearComposerStopStateForTests, clearPendingComposerStop, usePersistentComposerStop } from "./usePersistentComposerStop.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class TestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  autoAckStop = false;
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) {
    this.sent.push(frame);
    if (this.autoAckStop && frame.type === "stop_thread") {
      queueMicrotask(() => {
        this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} } as HostFrame);
      });
    }
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState(cb: (s: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }
  close() {}
  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }
}

const PROVIDERS: ServerProviderEntry[] = [
  {
    instanceId: "claudeAgent",
    label: "Claude Agent",
    driver: "claudeAgent",
    kind: "builtin",
    enabled: true,
    models: [{ id: "claude-opus-4-6", label: "Claude Opus 4.6", supportsReasoning: true, defaultReasoningEffort: "high" }],
    status: { instanceId: "claudeAgent", driver: "claudeAgent", label: "Claude Agent", state: "ready", auth: { status: "authenticated" }, quota: null, checkedAt: "2026-12-01T00:00:00Z", models: [] },
  },
  {
    instanceId: "codex",
    label: "Codex",
    driver: "codex",
    kind: "builtin",
    enabled: true,
    models: [{ id: "gpt-5", label: "GPT-5", supportsReasoning: true, defaultReasoningEffort: "high" }],
    status: { instanceId: "codex", driver: "codex", label: "Codex", state: "ready", auth: { status: "authenticated" }, quota: null, checkedAt: "2026-12-01T00:00:00Z", models: [] },
  },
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
  Object.defineProperty(document, "fonts", {
    configurable: true,
    value: {
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      ready: Promise.resolve(),
    },
  });
  if (typeof globalThis.DOMRect === "undefined") {
    globalThis.DOMRect = class {
      x: number;
      y: number;
      width: number;
      height: number;
      constructor(x = 0, y = 0, width = 0, height = 0) {
        this.x = x;
        this.y = y;
        this.width = width;
        this.height = height;
      }
      get top() { return this.y; }
      get left() { return this.x; }
      get right() { return this.x + this.width; }
      get bottom() { return this.y + this.height; }
      toJSON() { return {}; }
    } as unknown as typeof DOMRect;
  }
  if (!Range.prototype.getBoundingClientRect) {
    Range.prototype.getBoundingClientRect = (() => new DOMRect(0, 0, 0, 0)) as unknown as Range["getBoundingClientRect"];
  }
  window.matchMedia = vi.fn((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn(() => false),
  })) as unknown as typeof window.matchMedia;
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
    cb(0);
    return 1;
  }) as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = vi.fn() as unknown as typeof cancelAnimationFrame;
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  }
  HTMLElement.prototype.scrollIntoView = vi.fn();
});

afterEach(() => {
  vi.useRealTimers();
  clearComposerStopStateForTests();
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

function mountWithHost(client: HostClient, node: React.ReactNode, nowIso = NOW_ISO) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  let root: Root | null = createRoot(host);
  const renderNode = (next: React.ReactNode) => {
    act(() => {
      root?.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(nowIso), desktop: false, build: null },
          children: createElement(ProvidersProvider, {
            port: hostProviderPort(client),
            children: next,
          }),
        }),
      );
    });
  };
  renderNode(node);
  mountedCleanups.push(() => {
    act(() => {
      root?.unmount();
      root = null;
    });
    host.remove();
  });
  return { host, rerender: renderNode };
}

function seedCards(transport: TestTransport, cards: ReadonlyArray<ThreadCard>) {
  const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
  if (!cardsSub || cardsSub.type !== "subscribe_cards") {
    throw new Error("expected subscribe_cards frame");
  }
  act(() => {
    transport.emit({ type: "cards_reset", subId: cardsSub.subId, reason: "epoch_changed", epoch: "e1" });
    for (const card of cards) {
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card });
    }
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: cards.length } });
  });
}

function seedThreadView(transport: TestTransport, threadId: string, lines: ReadonlyArray<LogLine>, machineNodeId?: string) {
  const subs = transport.sent.filter(
    (f): f is Extract<ClientFrame, { type: "subscribe_thread" }> =>
      f.type === "subscribe_thread" && f.threadId === threadId && (machineNodeId === undefined || f.machine?.nodeId === machineNodeId),
  );
  const sub = subs.at(-1);
  if (!sub) return;
  const viewKey = machineNodeId ? threadKey(threadId, { nodeId: machineNodeId }) : threadId;
  act(() => {
    for (const l of lines) transport.emit({ type: "thread_event", subId: sub.subId, threadId: viewKey, line: l });
    transport.emit({
      type: "thread_caught_up",
      subId: sub.subId,
      threadId: viewKey,
      cursor: { epoch: "e1", seq: lines.at(-1)?.seq ?? 0 },
    });
  });
}

describe("Fix 1: BotChat background-work turn hold, banner stack, and remote stop machine", () => {
  it("renders backgroundWork timeline hold, V1ThreadComposerBannerStack, and forwards machine on BotChat Stop", () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const peerStudio: MachineRef = { nodeId: "peer-studio", name: "Mac Studio" };
    const botCard = makeCard("bot-main", {
      kind: "bot",
      botId: "main",
      title: "Chief of Staff",
      machine: peerStudio,
      status: "idle",
      updatedAt: "2026-12-01T10:00:00Z",
    });
    const childCard = makeCard("bot-child", {
      kind: "worker",
      title: "Verify deploy logs",
      machine: peerStudio,
      parent: { threadId: "bot-main", byItemId: "item-bot-1" },
      status: "running",
      activeRunId: "run-child-1",
      activeRunStartedAt: "2026-12-01T10:01:00Z",
      updatedAt: "2026-12-01T10:01:00Z",
    });
    const bot: BotRowData = {
      botId: "main",
      name: "GOAT",
      purpose: "Chief",
      role: "main",
      face: { shape: "squircle", color: "goat", goat: true },
      threadId: "bot-main",
      card: botCard,
      state: "idle",
      line: "",
      updatedAt: botCard.updatedAt,
    };

    const { host, rerender } = mountWithHost(client, createElement(BotChat, { bot, onOpenTask: vi.fn() }));
    seedCards(transport, [botCard, childCard]);
    seedThreadView(transport, "bot-main", [
      makeLine(1, "2026-12-01T09:59:00Z", {
        type: "input.accepted",
        inputId: "in-1",
        text: "Check staging",
        mode: "followup",
        from: { kind: "user" },
        clientRequestId: "cr-1",
      }),
      makeLine(2, "2026-12-01T09:59:01Z", { type: "run.started", runId: "run-parent-0", inputIds: ["in-1"], generation: 1, engineRef: null }),
      makeLine(3, "2026-12-01T10:00:00Z", { type: "run.finished", runId: "run-parent-0", outcome: "completed" }),
    ]);

    // Idle bot with a running child: the background-work banner shows it and the timeline has no live row
    // (GOAT 1 parks the turn at idle, models.ts:252-266 @ 916b5ccc1b2; owner report 2026-12-05).
    const banner = host.querySelector('[data-composer-banner-drawer="true"] [data-composer-banner-surface="attached"]');
    expect(banner).not.toBeNull();
    expect(banner?.textContent).toContain("Verify deploy logs");
    expect(host.querySelector('[data-goat2-timeline-root]')?.textContent ?? "").not.toMatch(/Working|Thinking/);

    // Now make the remote bot itself running and click Stop: must forward bot.card.machine on stop_thread!
    const runningBotCard: ThreadCard = {
      ...botCard,
      status: "running",
      activeRunId: "run-bot-1",
      activeRunStartedAt: "2026-12-01T10:02:00Z",
      appliedSeq: 3,
      updatedAt: "2026-12-01T10:02:00Z",
    };
    const runningBot: BotRowData = { ...bot, card: runningBotCard, state: "working" };
    rerender(createElement(BotChat, { bot: runningBot, onOpenTask: vi.fn() }));
    seedCards(transport, [runningBotCard, childCard]);

    const stopBtn = host.querySelector<HTMLElement>("[data-bot-stop]");
    expect(stopBtn).not.toBeNull();
    act(() => {
      stopBtn?.click();
    });
    const stopFrames = transport.sent.filter((f) => f.type === "stop_thread");
    expect(stopFrames.length).toBe(1);
    expect(stopFrames[0]).toMatchObject({
      type: "stop_thread",
      threadId: "bot-main",
      machine: peerStudio,
      // A click that arrives late never stops the bot's next run.
      expectedRunId: "run-bot-1",
    });
    // Double-click guard while stop is pending
    act(() => {
      stopBtn?.click();
    });
    expect(transport.sent.filter((f) => f.type === "stop_thread").length).toBe(1);
    expect(host.querySelector("[data-bot-stop]")?.getAttribute("aria-label")).toBe("Stopping…");
    expect(host.querySelector("[data-bot-stop]")?.getAttribute("aria-disabled")).toBe("true");
  });
});

describe("Fix 2: Machine-scoped child matching & remote delegated child handling", () => {
  it("scopes child matching by machine identity and handles local-parent + remote-delegated-child without cross-machine leaks", () => {
    const peerStudio: MachineRef = { nodeId: "peer-studio", name: "Studio" };
    const peerMini: MachineRef = { nodeId: "peer-mini", name: "Mini" };
    const localParent = makeCard("t-shared", { status: "idle" });
    const remoteStudioParent = makeCard("t-shared", { machine: peerStudio, status: "idle" });
    const collidingRemoteChildOnStudio = makeCard("child-studio", {
      kind: "worker",
      machine: peerStudio,
      parent: { threadId: "t-shared", byItemId: "item-s1" },
      status: "running",
      activeRunId: "r-cs",
      updatedAt: "2026-12-01T10:02:00Z",
    });
    const remoteDelegatedFromLocal = makeCard("child-del-local", {
      kind: "worker",
      machine: peerStudio,
      parent: null,
      launchedBy: {
        kind: "launch",
        threadId: "t-shared",
        threadTitle: "Local",
        environmentId: "local-node-abc",
        environmentLabel: null,
        via: "delegate_task",
      },
      status: "running",
      activeRunId: "r-cdl",
      updatedAt: "2026-12-01T10:03:00Z",
    });
    const remoteDelegatedFromMini = makeCard("child-del-mini", {
      kind: "worker",
      machine: peerStudio,
      parent: null,
      launchedBy: {
        kind: "launch",
        threadId: "t-shared",
        threadTitle: "Mini",
        environmentId: "peer-mini",
        environmentLabel: null,
        via: "delegate_task",
      },
      status: "running",
      activeRunId: "r-cdm",
      updatedAt: "2026-12-01T10:04:00Z",
    });
    const miniOtherCard = makeCard("other-mini", { machine: peerMini });

    const cards: Record<string, ThreadCard> = {
      [threadKey(localParent.id, localParent.machine)]: localParent,
      [threadKey(remoteStudioParent.id, remoteStudioParent.machine)]: remoteStudioParent,
      [threadKey(collidingRemoteChildOnStudio.id, collidingRemoteChildOnStudio.machine)]: collidingRemoteChildOnStudio,
      [threadKey(remoteDelegatedFromLocal.id, remoteDelegatedFromLocal.machine)]: remoteDelegatedFromLocal,
      [threadKey(remoteDelegatedFromMini.id, remoteDelegatedFromMini.machine)]: remoteDelegatedFromMini,
      [threadKey(miniOtherCard.id, miniOtherCard.machine)]: miniOtherCard,
    };

    // Local parent matches remoteDelegatedFromLocal (local-node-abc is not a remote node),
    // but NOT collidingRemoteChildOnStudio (peer-studio) and NOT remoteDelegatedFromMini (known remote peer-mini).
    const studioKey = threadKey(remoteStudioParent.id, remoteStudioParent.machine);
    expect(
      pendingBackgroundWorkHoldsTurn({
        parentThreadId: localParent.id,
        cards,
        agents: [],
        runningItems: null,
        isParentRunning: false,
        fenced: false,
        parentCard: localParent,
      }),
    ).toBe(true);

    // deriveStopAgentsTargetsForChildren targets only direct same-machine children (so local parent skips cross-machine
    // delegated children while remote parent targets its own direct children for forwarded stop_agents)
    expect(deriveStopAgentsTargetsForChildren(localParent.id, cards, localParent)).toEqual([]);
    expect(deriveStopAgentsTargetsForChildren(studioKey, cards, remoteStudioParent)).toEqual([
      { kind: "thread", threadId: "child-studio", expectedRunId: "r-cs" },
    ]);

    // workerThreads in cardSelectors scopes by machine key
    const state: HostState = { ...emptyState(), cards };
    expect(workerThreads(state, localParent.id).map((c) => c.id)).toEqual(["child-del-local"]);
    expect(workerThreads(state, studioKey).map((c) => c.id)).toEqual(["child-studio"]);

    // Rendered V1ThreadComposerBannerStack scopes child waiting banners by machine identity
    const waitingStudioChild: ThreadCard = {
      ...collidingRemoteChildOnStudio,
      title: "Studio Waiting Child",
      status: "needs_you",
      needsYou: { kind: "question", summary: "Pick one?" },
    };
    const waitingCards: Record<string, ThreadCard> = {
      ...cards,
      [threadKey(waitingStudioChild.id, waitingStudioChild.machine)]: waitingStudioChild,
    };
    const tBanner = new TestTransport();
    const bannerClient = new HostClient(tBanner, { outbox: memoryStorage(), cache: null, demo: null });
    const noopAsync = async () => {};
    const { host: localBannerHost } = mountWithHost(
      bannerClient,
      createElement(V1I18n, {
        children: createElement(V1ThreadComposerBannerStack, {
          threadId: localParent.id,
          card: localParent,
          cards: waitingCards,
          lines: [],
          runningItems: {},
          agents: [],
          isRunning: false,
          fenced: false,
          parentAwaitingUser: false,
          hasBlockingTopDrawer: false,
          composerHasContent: false,
          stoppingBackgroundWork: false,
          currentCheckoutBranch: null,
          restoringBranch: false,
          onOpenThread: vi.fn(),
          onStopBackgroundWork: noopAsync,
          onSendGoalCommand: noopAsync,
          onRestoreBranch: vi.fn(),
        }),
      }),
    );
    expect(localBannerHost.textContent ?? "").not.toContain("Studio Waiting Child");

    const { host: studioBannerHost } = mountWithHost(
      bannerClient,
      createElement(V1I18n, {
        children: createElement(V1ThreadComposerBannerStack, {
          threadId: studioKey,
          card: remoteStudioParent,
          cards: waitingCards,
          lines: [],
          runningItems: {},
          agents: [],
          isRunning: false,
          fenced: false,
          parentAwaitingUser: false,
          hasBlockingTopDrawer: false,
          composerHasContent: false,
          stoppingBackgroundWork: false,
          currentCheckoutBranch: null,
          restoringBranch: false,
          onOpenThread: vi.fn(),
          onStopBackgroundWork: noopAsync,
          onSendGoalCommand: noopAsync,
          onRestoreBranch: vi.fn(),
        }),
      }),
    );
    expect(studioBannerHost.textContent ?? "").toContain("Studio Waiting Child");
  });

  it("stops remote delegated children directly with machine when stopping background work for an idle parent", () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    // "local-node" is this machine: the remote delegated child names it as its launcher's machine.
    knowLocalNode(client, "local-node");
    const peerStudio: MachineRef = { nodeId: "peer-studio", name: "Studio" };
    const parent = makeCard("p-local", { status: "idle" });
    const remoteDelegated = makeCard("c-remote-del", {
      kind: "worker",
      title: "Run remote benchmark",
      machine: peerStudio,
      parent: null,
      launchedBy: {
        kind: "launch",
        threadId: "p-local",
        threadTitle: "Parent",
        environmentId: "local-node",
        environmentLabel: null,
        via: "delegate_task",
      },
      status: "running",
      activeRunId: "run-del-1",
      updatedAt: "2026-12-01T10:02:00Z",
    });
    const cards: Record<string, ThreadCard> = {
      [parent.id]: parent,
      [threadKey(remoteDelegated.id, remoteDelegated.machine)]: remoteDelegated,
    };

    const { host } = mountWithHost(client, createElement(ThreadColumn, { card: parent, cards, onStarted: vi.fn() }));
    seedCards(transport, Object.values(cards));
    seedThreadView(transport, parent.id, []);

    const stopBgBtn = [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Stop");
    expect(stopBgBtn).toBeDefined();
    act(() => {
      stopBgBtn?.click();
    });

    const stopFrames = transport.sent.filter((f) => f.type === "stop_thread");
    expect(stopFrames).toHaveLength(1);
    expect(stopFrames[0]).toMatchObject({
      type: "stop_thread",
      threadId: "c-remote-del",
      machine: peerStudio,
    });
  });

  it("handles remote Lineage / AgentDetail viewThreadId / Sidebar delegated row rendering", async () => {
    const peerStudio: MachineRef = { nodeId: "peer-studio", name: "Studio" };
    const localParent = makeCard("p1", { title: "Local Colliding Parent" });
    const remoteGrand = makeCard("p1", { title: "Remote Studio Parent", machine: peerStudio });
    const remoteLauncher = makeCard("launcher-1", { title: "Remote Launcher", machine: peerStudio });
    const remoteSelected = makeCard("sel-1", {
      title: "Remote Worker",
      machine: peerStudio,
      parent: { threadId: "p1", byItemId: "item-p1" },
      launchedBy: { kind: "launch", threadId: "launcher-1", threadTitle: "Fallback", environmentId: "peer-studio", environmentLabel: null },
    });
    const remoteChild = makeCard("child-1", {
      kind: "worker",
      title: "Grandchild Worker",
      machine: peerStudio,
      parent: { threadId: "sel-1", byItemId: "item-sel1" },
      status: "running",
      activeRunId: "r-gc",
    });

    const sidebarCards: Record<string, ThreadCard> = {
      [localParent.id]: localParent,
      [threadKey(remoteGrand.id, remoteGrand.machine)]: remoteGrand,
      [threadKey(remoteLauncher.id, remoteLauncher.machine)]: remoteLauncher,
      [threadKey(remoteSelected.id, remoteSelected.machine)]: remoteSelected,
      [threadKey(remoteChild.id, remoteChild.machine)]: remoteChild,
    };

    const remoteChildKey = threadKey(remoteChild.id, peerStudio);
    const selectedKey = threadKey(remoteSelected.id, peerStudio);

    // V1AgentsDetailsSection with remote parent receives selectedKey as threadId
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const opened: string[] = [];
    const { host } = mountWithHost(
      client,
      createElement(V1AgentsDetailsSection, {
        threadId: selectedKey,
        card: remoteSelected,
        cards: sidebarCards,
        onOpenThread: (id) => opened.push(id),
      }),
    );
    seedCards(transport, Object.values(sidebarCards));

    const parentBtn = [...host.querySelectorAll("button")].find((b) => b.textContent?.includes("Remote Studio Parent"));
    expect(parentBtn).toBeDefined();
    expect(parentBtn?.hasAttribute("disabled")).toBe(false);
    act(() => {
      parentBtn?.click();
    });
    expect(opened[0]).toBe(threadKey("p1", peerStudio));

    // Grandchild on remote parent renders cleanly
    expect(host.textContent).toContain("Grandchild Worker");

    // AgentDetail uses agent.viewThreadId ?? agent.childThreadId for child card lookup / message send
    const sendSpy = vi.fn().mockResolvedValue(undefined);
    const remoteAgentEntry: AgentEntry = {
      key: `thread:${remoteChildKey}`,
      origin: "app_owned",
      parentThreadId: "sel-1",
      childThreadId: "child-1",
      viewThreadId: remoteChildKey,
      itemId: null,
      runId: null,
      driver: "codex",
      subagentId: null,
      title: "Grandchild Worker",
      task: "Do work",
      providerInstanceId: "codex",
      model: "gpt-5",
      effort: null,
      lifecycle: "running",
      needsYou: false,
      createdAt: Date.parse("2026-12-01T10:00:00Z"),
      updatedAt: Date.parse("2026-12-01T10:00:00Z"),
      summary: null,
      canOpen: true,
      canStop: true,
      canOpenDetail: true,
    };
    const { host: detailHost } = mountWithHost(
      client,
      createElement(AgentDetail, {
        agent: remoteAgentEntry,
        visible: true,
        provider: PROVIDERS[1] ?? null,
        loadDetail: vi.fn().mockResolvedValue({ kind: "unavailable", reason: "mock" }),
        onBack: vi.fn(),
        onOpenThread: vi.fn(),
        sendMessage: sendSpy,
      }),
    );
    const msgInput = detailHost.querySelector<HTMLTextAreaElement | HTMLInputElement>("textarea, input[type='text']");
    if (msgInput) {
      act(() => {
        const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(msgInput), "value")?.set;
        setter?.call(msgInput, "hello remote child");
        msgInput.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const submitBtn = [...detailHost.querySelectorAll("button")].find((b) => b.getAttribute("type") === "submit" || b.textContent?.includes("Send"));
      act(() => {
        submitBtn?.click();
      });
      expect(sendSpy).toHaveBeenCalledWith(remoteChildKey, "hello remote child");
    }

    // ThreadSidebarList renders remote delegated child nested cleanly under its local owner
    const t2 = new TestTransport();
    t2.autoAckStop = true;
    const c2 = new HostClient(t2, { outbox: memoryStorage(), cache: null, demo: null });
    const mainCard = makeCard("main-owner", { title: "Main Owner", updatedAt: "2026-12-01T10:00:00Z" });
    const delegatedRunning = makeCard("del-run", {
      title: "Delegated Worker",
      machine: peerStudio,
      status: "running",
      activeRunId: "r-del",
      launchedBy: {
        kind: "launch",
        threadId: "main-owner",
        threadTitle: "Main Owner",
        environmentId: "local-node",
        environmentLabel: null,
        via: "delegate_task",
      },
      updatedAt: "2026-12-01T10:01:00Z",
    });
    const noop = () => {};
    const { host: sbHost } = mountWithHost(
      c2,
      createElement(V1I18n, {
        children: createElement(ThreadSidebarList, {
          cards: {
            [mainCard.id]: mainCard,
            [threadKey(delegatedRunning.id, delegatedRunning.machine)]: delegatedRunning,
          },
          activeThreadId: threadKey(delegatedRunning.id, delegatedRunning.machine),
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
    expect(sbHost.textContent).toContain("Main Owner");
    expect(sbHost.textContent).toContain("Delegated Worker");
  });
});

describe("Fix 3: Composer Stop disabled guard, persistence across switches, and 10s unresponsive timeout", () => {
  it("prevents double-click, persists Stopping across thread switches, clears on run change, and transitions to unresponsive at 10s", () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    vi.setSystemTime(new Date("2026-12-01T10:05:00.000Z"));
    const transport = new TestTransport();
    transport.autoAckStop = true;
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const cardA = makeCard("t-stop-a", {
      title: "Thread A",
      status: "running",
      activeRunId: "run-a1",
      activeRunStartedAt: "2026-12-01T10:04:00.000Z",
    });
    const cardB = makeCard("t-stop-b", {
      title: "Thread B",
      status: "running",
      activeRunId: "run-b1",
      activeRunStartedAt: "2026-12-01T10:04:30.000Z",
    });
    const cards: Record<string, ThreadCard> = { [cardA.id]: cardA, [cardB.id]: cardB };

    const { host, rerender } = mountWithHost(client, createElement(ThreadColumn, { card: cardA, cards, onStarted: vi.fn() }));
    seedCards(transport, [cardA, cardB]);
    seedThreadView(transport, cardA.id, [
      makeLine(1, "2026-12-01T10:04:00Z", { type: "run.started", runId: "run-a1", inputIds: [], generation: 1, engineRef: null }),
    ]);

    const stopBtnA = host.querySelector<HTMLElement>('[data-composer-primary-action][aria-label="Stop"]');
    expect(stopBtnA).not.toBeNull();
    act(() => {
      stopBtnA?.click();
      stopBtnA?.click();
    });
    expect(transport.sent.filter((f) => f.type === "stop_thread")).toHaveLength(1);

    const stoppingBtnA = host.querySelector<HTMLElement>('[data-composer-primary-action][aria-label="Stopping…"]');
    expect(stoppingBtnA).not.toBeNull();
    expect(stoppingBtnA?.getAttribute("aria-disabled")).toBe("true");
    expect(host.querySelector('[data-composer-banner-surface="attached"]')?.textContent).toContain("Stopping");

    // Switch away to Thread B -> B must NOT be stopping
    rerender(createElement(ThreadColumn, { card: cardB, cards, onStarted: vi.fn() }));
    seedThreadView(transport, cardB.id, [
      makeLine(1, "2026-12-01T10:04:30Z", { type: "run.started", runId: "run-b1", inputIds: [], generation: 1, engineRef: null }),
    ]);
    expect(host.querySelector('[data-composer-primary-action][aria-label="Stop"]')).not.toBeNull();

    // Switch back to Thread A within 10s while same run-a1 is still active -> Stopping state persisted!
    rerender(createElement(ThreadColumn, { card: cardA, cards, onStarted: vi.fn() }));
    expect(host.querySelector('[data-composer-primary-action][aria-label="Stopping…"]')?.getAttribute("aria-disabled")).toBe("true");
    expect(host.querySelector('[data-composer-banner-surface="attached"]')?.textContent).toContain("Stopping");

    // Advance 10s while still on Thread A & same run -> transitions to unresponsive
    act(() => {
      vi.advanceTimersByTime(10_000);
    });
    expect(host.querySelector('[data-composer-banner-surface="attached"]')?.textContent).toContain("Agent not responding to Stop");
    expect(host.querySelector('[data-composer-primary-action][aria-label="Stop"]')).not.toBeNull();

    // New run starts on Thread A -> stale pendingStop clears
    const nextRunCardA: ThreadCard = { ...cardA, activeRunId: "run-a2", activeRunStartedAt: "2026-12-01T10:06:00.000Z" };
    rerender(createElement(ThreadColumn, { card: nextRunCardA, cards: { ...cards, [cardA.id]: nextRunCardA }, onStarted: vi.fn() }));
    seedThreadView(transport, cardA.id, [
      makeLine(1, "2026-12-01T10:04:00Z", { type: "run.started", runId: "run-a1", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, "2026-12-01T10:05:30Z", { type: "run.finished", runId: "run-a1", outcome: "interrupted" }),
      makeLine(3, "2026-12-01T10:06:00Z", { type: "run.started", runId: "run-a2", inputIds: [], generation: 1, engineRef: null }),
    ]);
    expect(host.querySelector('[data-composer-banner-surface="attached"]')?.textContent ?? "").not.toContain("Agent not responding to Stop");
  });

  it("scopes in-flight stop tokens across run changes so deferred A responses never block or clobber B", async () => {
    type Deferred = {
      readonly promise: Promise<{ readonly ok: boolean }>;
      readonly resolve: (value: { readonly ok: boolean }) => void;
      readonly reject: (reason?: unknown) => void;
    };
    const makeDeferred = (): Deferred => {
      let resolve!: (value: { readonly ok: boolean }) => void;
      let reject!: (reason?: unknown) => void;
      const promise = new Promise<{ readonly ok: boolean }>((res, rej) => {
        resolve = res;
        reject = rej;
      });
      return { promise, resolve, reject };
    };

    const deferreds: Deferred[] = [];
    const onStop = vi.fn(() => {
      const d = makeDeferred();
      deferreds.push(d);
      return d.promise;
    });

    let latest!: ReturnType<typeof usePersistentComposerStop>;
    function Harness(props: {
      readonly activeRunId: string | null;
      readonly running: boolean;
      readonly fenced?: boolean;
    }) {
      latest = usePersistentComposerStop({
        threadKey: "t-token",
        rawThreadId: "t-token",
        activeRunId: props.activeRunId,
        running: props.running,
        fenced: props.fenced ?? false,
        onStop,
      });
      return null;
    }

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    mountedCleanups.push(() => {
      act(() => root.unmount());
      host.remove();
    });
    const renderHarness = (props: { readonly activeRunId: string | null; readonly running: boolean; readonly fenced?: boolean }) => {
      act(() => root.render(createElement(Harness, props)));
    };

    // 1. Start run-A and send Stop (deferred, still in flight)
    renderHarness({ activeRunId: "run-A", running: true });
    act(() => latest.requestStop());
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(latest.isStopping).toBe(true);
    expect(latest.runStop?.runId).toBe("run-A");

    // 2. Run-A ends and run-B starts while run-A's stop request is STILL pending
    renderHarness({ activeRunId: "run-B", running: true });
    expect(latest.isStopping).toBe(false);
    expect(latest.runStop).toBeNull();

    // Clicking Stop on run-B must immediately dispatch even though run-A's stop never settled
    act(() => latest.requestStop());
    expect(onStop).toHaveBeenCalledTimes(2);
    expect(latest.isStopping).toBe(true);
    expect(latest.runStop?.runId).toBe("run-B");

    // 3. Late failed response to run-A must NOT clear run-B's record or in-flight guard
    await act(async () => {
      deferreds[0]!.resolve({ ok: false });
      await Promise.resolve();
    });
    expect(latest.isStopping).toBe(true);
    expect(latest.runStop?.runId).toBe("run-B");
    act(() => latest.requestStop());
    expect(onStop).toHaveBeenCalledTimes(2);

    // 4. Reset + fresh Stop on the same run-B; late rejection of earlier run-B stop must NOT clobber the newer one
    act(() => clearPendingComposerStop("t-token"));
    expect(latest.isStopping).toBe(false);
    act(() => latest.requestStop());
    expect(onStop).toHaveBeenCalledTimes(3);
    expect(latest.isStopping).toBe(true);
    await act(async () => {
      deferreds[1]!.reject(new Error("late timeout"));
      await Promise.resolve();
    });
    expect(latest.isStopping).toBe(true);
    expect(latest.runStop?.runId).toBe("run-B");
    act(() => latest.requestStop());
    expect(onStop).toHaveBeenCalledTimes(3);

    // 5. Settle active stop #3 ok, then check null-activeRunId in-flight clears on idle
    await act(async () => {
      deferreds[2]!.resolve({ ok: true });
      await Promise.resolve();
    });
    renderHarness({ activeRunId: null, running: false });
    renderHarness({ activeRunId: null, running: true });
    act(() => latest.requestStop());
    expect(onStop).toHaveBeenCalledTimes(4);
    expect(latest.isStopping).toBe(true);
    renderHarness({ activeRunId: null, running: false });
    renderHarness({ activeRunId: null, running: true });
    expect(latest.isStopping).toBe(false);
    act(() => latest.requestStop());
    expect(onStop).toHaveBeenCalledTimes(5);
    await act(async () => {
      deferreds[3]!.resolve({ ok: false });
      deferreds[4]!.resolve({ ok: true });
      await Promise.resolve();
    });
  });
});
