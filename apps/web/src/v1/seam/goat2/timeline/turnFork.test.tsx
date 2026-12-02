// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
  }) => {
    const { createElement: h, Fragment } = require("react");
    return h(
      "div",
      { "data-mock-legend-list": "" },
      props.data.map((item, index) =>
        h(
          Fragment,
          { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) },
          props.renderItem({ item, index }),
        ),
      ),
      typeof props.ListFooterComponent === "function"
        ? h(props.ListFooterComponent)
        : props.ListFooterComponent ?? null,
    );
  },
}));
import { ThreadId } from "@goat/contracts";
import { canForkProjectedAssistantItem } from "@goat/client-runtime/state/thread-workflows";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import { OfflineTransport } from "../../../../host/transport.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { toastManager } from "../../../components/ui/toast.tsx";
import { V2ItemInspector } from "../../../components/chat/V2ItemInspector.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { useV2ItemSupport } from "../../state/v2ItemSupport.ts";
import { projectGoat2Lines } from "./projectThread.ts";
import { TimelineProjectedItemsContext, TimelineThreadContext } from "./threadContext.ts";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

// LegendList and useMediaQuery rely on ResizeObserver and window.matchMedia in jsdom.
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  window.matchMedia = () =>
    ({
      matches: false,
      media: "",
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }) as MediaQueryList;
}

function makeCard(id: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return {
    ...base,
    id,
    kind: "user",
    projectId: "proj-1",
    sideChatOf: undefined,
    workspace: {
      mode: "local",
      root: "/repo",
      worktreePath: null,
      branch: "main",
      baseRef: null,
      managed: false,
      preparation: null,
    },
    ...overrides,
  };
}

function twoTurnLines(threadId: string): LogLine[] {
  const t0 = "2026-12-01T00:00:00.000Z";
  const t1 = "2026-12-01T00:00:05.000Z";
  const t2 = "2026-12-01T00:00:10.000Z";
  const t3 = "2026-12-01T00:00:15.000Z";
  return [
    makeLine(1, t0, { type: "input.accepted", inputId: "in-1", text: "First question", from: { kind: "user" }, mode: "steer" }),
    makeLine(2, t0, { type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null }),
    makeLine(3, t1, {
      type: "item.completed",
      runId: "r-1",
      engineLocator: null,
      item: makeItem(threadId, "r-1", "asst-1", t1, {
        type: "assistant_message",
        messageId: "asst-1",
        text: "First answer",
        streaming: false,
      }),
    }),
    makeLine(4, t1, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    makeLine(5, t2, { type: "input.accepted", inputId: "in-2", text: "Second question", from: { kind: "user" }, mode: "steer" }),
    makeLine(6, t2, { type: "run.started", runId: "r-2", inputIds: ["in-2"], generation: 1, engineRef: null }),
    makeLine(7, t3, {
      type: "item.completed",
      runId: "r-2",
      engineLocator: null,
      item: makeItem(threadId, "r-2", "asst-2", t3, {
        type: "assistant_message",
        messageId: "asst-2",
        text: "Second answer",
        streaming: false,
      }),
    }),
    makeLine(8, t3, { type: "run.finished", runId: "r-2", outcome: "completed" }),
  ];
}

describe("Turn Fork (v2ItemSupport + onForkFromRun + TurnForkMenu + FakeHost)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    container = document.createElement("div");
    container.style.height = "600px";
    document.body.appendChild(container);
    root = createRoot(container);
    // @legendapp/list reads clientHeight/offsetHeight to compute visible virtualized rows in jsdom.
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(function (this: HTMLElement) {
      return Number.parseFloat(this.style.height) || 600;
    });
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) {
      return Number.parseFloat(this.style.height) || 60;
    });
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(600);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const height = Number.parseFloat(this.style.height) || 60;
      return {
        width: 600,
        height,
        top: 0,
        left: 0,
        bottom: height,
        right: 600,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      } as DOMRect;
    });
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    vi.restoreAllMocks();
  });

  it("useV2ItemSupport enables fork on connected user threads and disables on bots, side chats, and offline", async () => {
    const world = demoWorld();
    const userCard = makeCard("t-user");
    const botCard = makeCard("t-bot", { kind: "bot", botId: "main" });
    const sideCard = makeCard("t-side", { sideChatOf: "t-user" });
    world.threads["t-user"] = { card: userCard, lines: twoTurnLines("t-user") };
    world.threads["t-bot"] = { card: botCard, lines: twoTurnLines("t-bot") };
    world.threads["t-side"] = { card: sideCard, lines: twoTurnLines("t-side") };

    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });

    const projected = projectGoat2Lines("t-user", twoTurnLines("t-user"));
    const assistantItem = projected.visibleTurnItems.find((p) => p.item.type === "assistant_message")!;

    let canForkResult = false;
    function Probe({ threadId }: { readonly threadId: string }) {
      const support = useV2ItemSupport({
        environmentId: GOAT2_ENVIRONMENT_ID,
        sourceThreadId: ThreadId.make(threadId),
        sourceItemId: assistantItem.sourceItemId,
      });
      canForkResult = canForkProjectedAssistantItem({
        projectedItem: assistantItem,
        capabilities: support.providerSession?.capabilities,
      });
      return null;
    }

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(TimelineThreadContext.Provider, {
            value: "t-user",
            children: createElement(Probe, { threadId: "t-user" }),
          }),
        }),
      );
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(canForkResult).toBe(true);

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(Probe, { threadId: "t-bot" }),
        }),
      );
    });
    expect(canForkResult).toBe(false);

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(Probe, { threadId: "t-side" }),
        }),
      );
    });
    expect(canForkResult).toBe(false);

    const offlineClient = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client: offlineClient, now: () => new Date(), desktop: false, build: null },
          children: createElement(Probe, { threadId: "t-user" }),
        }),
      );
    });
    expect(canForkResult).toBe(false);
  });

  it("V2ItemInspector activates Roll back button for ready checkpoint items via useV2ItemSupport", async () => {
    const t0 = "2026-12-01T00:00:00.000Z";
    const checkpointLines: LogLine[] = [
      makeLine(1, t0, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: makeItem("t-ckpt", "r-1", "ckpt-item-1", t0, {
          type: "checkpoint",
          checkpointId: "ckpt-1",
          scopeId: "scope-1",
          status: "completed",
          files: [{ path: "src/a.ts", kind: "modified", additions: 3, deletions: 1 }],
        }),
      }),
    ];
    const projected = projectGoat2Lines("t-ckpt", checkpointLines);
    const ckptItem = projected.visibleTurnItems.find((p) => p.item.type === "checkpoint");
    expect(ckptItem).toBeDefined();
    const map = new Map([[ckptItem!.sourceItemId, ckptItem!]]);
    const onRollbackCheckpoint = vi.fn();

    await act(async () => {
      root.render(
        createElement(TimelineProjectedItemsContext.Provider, {
          value: map,
          children: createElement(V2ItemInspector, {
            environmentId: GOAT2_ENVIRONMENT_ID,
            projectedItem: ckptItem!,
            onOpenThread: vi.fn(),
            onRollbackCheckpoint,
            onImageExpand: vi.fn(),
          }),
        }),
      );
    });

    const rollbackBtn = [...container.querySelectorAll("button")].find((b) =>
      b.textContent?.includes("Roll back"),
    );
    expect(rollbackBtn).toBeDefined();
    act(() => rollbackBtn!.click());
    expect(onRollbackCheckpoint).toHaveBeenCalledWith({
      checkpointId: "ckpt-1",
      scopeId: "scope-1",
    });
  });

  it("opens TurnForkMenu on completed assistant response, forks in same/new worktree, navigates, and handles errors", async () => {
    const world = demoWorld();
    const lines = twoTurnLines("t-fork-ui");
    const card = makeCard("t-fork-ui");
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "vcsDiff").mockResolvedValue({
      scope: "turn",
      state: "ready",
      files: [],
      totals: { count: 0, additions: 0, deletions: 0 },
      turns: [],
    });
    const commandSpy = vi.spyOn(client, "command");
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-1");
    const onOpenThread = vi.fn();

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1ThreadTimeline, {
            threadId: card.id,
            lines,
            streaming: {},
            cwd: "/repo",
            onOpenThread,
          }),
        }),
      );
      await new Promise((r) => setTimeout(r, 30));
    });

    const forkButtons = container.querySelectorAll<HTMLButtonElement>(
      'button[aria-label="Fork from this response"]',
    );
    expect(forkButtons.length).toBeGreaterThanOrEqual(1);

    // Click first response's fork button -> opens TurnForkMenu
    await act(async () => {
      forkButtons[0]!.click();
    });

    const menu = container.querySelector('[role="menu"][data-turn-fork-menu]');
    expect(menu).not.toBeNull();
    expect(menu?.textContent).toContain("Fork from here");
    expect(menu?.textContent).toContain("Fork from here in new worktree");

    // Escape dismisses menu
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(container.querySelector('[data-turn-fork-menu]')).toBeNull();

    // Re-open and choose "Fork from here"
    await act(async () => {
      forkButtons[0]!.click();
    });
    const sameBtn = container.querySelector<HTMLButtonElement>('[data-turn-fork-option="same"]');
    expect(sameBtn).not.toBeNull();
    await act(async () => {
      sameBtn!.click();
      await new Promise((r) => setTimeout(r, 20));
    });

    expect(commandSpy).toHaveBeenCalledWith({
      type: "fork_thread",
      threadId: "t-fork-ui",
      runId: "r-1",
    });
    expect(onOpenThread).toHaveBeenCalledTimes(1);
    const forkedId = onOpenThread.mock.calls[0]![0] as string;
    expect(forkedId).toMatch(/^fork-/);

    // Re-open and choose "Fork from here in new worktree"
    await act(async () => {
      forkButtons[0]!.click();
    });
    const wtBtn = container.querySelector<HTMLButtonElement>('[data-turn-fork-option="worktree"]');
    await act(async () => {
      wtBtn!.click();
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(commandSpy).toHaveBeenCalledWith({
      type: "fork_thread",
      threadId: "t-fork-ui",
      runId: "r-1",
      worktree: { includeUncommitted: true },
    });
    expect(onOpenThread).toHaveBeenCalledTimes(2);

    // Error toast when fork_thread fails
    commandSpy.mockResolvedValueOnce({
      type: "command_result",
      reqId: "req-err",
      ok: false,
      error: { code: "internal", reason: "internal", message: "Worktree creation failed", retryable: false },
    });
    await act(async () => {
      forkButtons[0]!.click();
    });
    const retrySameBtn = container.querySelector<HTMLButtonElement>('[data-turn-fork-option="same"]');
    await act(async () => {
      retrySameBtn!.click();
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "error",
        title: "Could not fork thread",
        description: "Worktree creation failed",
      }),
    );
  });

  it("forks directly without opening a menu when the thread has no git repo or project", async () => {
    const world = demoWorld();
    const lines = twoTurnLines("t-fork-direct");
    const card = makeCard("t-fork-direct", { projectId: null, workspace: null });
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const commandSpy = vi.spyOn(client, "command");
    const onOpenThread = vi.fn();

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1ThreadTimeline, {
            threadId: card.id,
            lines,
            streaming: {},
            onOpenThread,
          }),
        }),
      );
      await new Promise((r) => setTimeout(r, 30));
    });

    const forkBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Fork from this response"]',
    );
    expect(forkBtn).not.toBeNull();

    await act(async () => {
      forkBtn!.click();
      await new Promise((r) => setTimeout(r, 20));
    });

    expect(container.querySelector('[data-turn-fork-menu]')).toBeNull();
    expect(commandSpy).toHaveBeenCalledWith({
      type: "fork_thread",
      threadId: "t-fork-direct",
      runId: "r-1",
    });
    expect(onOpenThread).toHaveBeenCalledTimes(1);
  });

  it("FakeHost fork_thread slices copied lines cleanly at the run.finished boundary and records forkedFrom", async () => {
    const world = demoWorld();
    const lines = twoTurnLines("t-slice");
    const card = makeCard("t-slice");
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    await new Promise((r) => setTimeout(r, 20));

    const res = await client.command({
      type: "fork_thread",
      threadId: "t-slice",
      runId: "r-1",
    });
    expect(res.ok).toBe(true);
    const forkedId = res.value!.threadId!;
    const forkedThread = fake.world.threads[forkedId]!;
    expect(forkedThread).toBeDefined();
    expect(forkedThread.card.forkedFrom).toEqual({
      threadId: "t-slice",
      epoch: world.epoch,
      seq: 4,
      runId: "r-1",
    });
    // Only Turn 1 lines should exist; Turn 2 ("Second question" / "Second answer" / r-2) must be excluded.
    expect(forkedThread.lines.map((l) => l.type)).toEqual([
      "input.accepted",
      "run.started",
      "item.completed",
      "run.finished",
    ]);
    expect(
      forkedThread.lines.some((l) => "runId" in l && l.runId === "r-2"),
    ).toBe(false);
  });
});
