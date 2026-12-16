// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { DeferredTurnForkMenu } from "./deferredRewindBranchDialog.ts";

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
import { ThreadId } from "@goat2/contracts";
import { canForkProjectedAssistantItem } from "@goat2/client-runtime/state/thread-workflows";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { __resetComposerDraftStoreForTests, composerDraftKeyForThread, getComposerDraft } from "../composer/composerDraftStore.ts";
import { OfflineTransport } from "../host/transport.ts";
import type { LogLine } from "../host/wire.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { installPalettePort, type PaletteHostPort } from "../palette/palettePort.ts";
import { V2ItemInspector } from "../components/chat/V2ItemInspector.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { useV2ItemSupport } from "../state/v2ItemSupport.ts";
import { projectGoat2Lines } from "./projectThread.ts";
import { TimelineProjectedItemsContext, TimelineThreadContext } from "./threadContext.ts";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";
import { V1I18n } from "../i18n.tsx";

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
  } as unknown as ThreadCard;
}

function twoTurnLines(threadId: string): LogLine[] {
  const t0 = "2026-12-01T00:00:00.000Z";
  const t1 = "2026-12-01T00:00:05.000Z";
  const t2 = "2026-12-01T00:00:10.000Z";
  const t3 = "2026-12-01T00:00:15.000Z";
  return [
    makeLine(1, t0, { type: "input.accepted", inputId: "in-1", text: "First question", from: { kind: "user" }, mode: "steer" } as unknown as Parameters<typeof makeLine>[2]),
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
    makeLine(5, t2, { type: "input.accepted", inputId: "in-2", text: "Second question", from: { kind: "user" }, mode: "steer" } as unknown as Parameters<typeof makeLine>[2]),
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
  // Loaded first so "no menu" checks see a menu that could have rendered, and re-opens never race the chunk.
  beforeAll(async () => {
    await DeferredTurnForkMenu.preload();
  });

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
    installPalettePort(null);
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
        } as Parameters<typeof HostProvider>[0]),
      );
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(canForkResult).toBe(true);

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(Probe, { threadId: "t-bot" }),
        } as Parameters<typeof HostProvider>[0]),
      );
    });
    expect(canForkResult).toBe(false);

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(Probe, { threadId: "t-side" }),
        } as Parameters<typeof HostProvider>[0]),
      );
    });
    expect(canForkResult).toBe(false);

    const offlineClient = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client: offlineClient, now: () => new Date(), desktop: false, build: null },
          children: createElement(Probe, { threadId: "t-user" }),
        } as Parameters<typeof HostProvider>[0]),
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
    installPalettePort({ activeThreadId: card.id } as PaletteHostPort);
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
        } as Parameters<typeof HostProvider>[0]),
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
    await vi.waitFor(() => {
      expect(container.querySelector('[role="menu"][data-turn-fork-menu]')).not.toBeNull();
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

  it("renders colliding inherited and child runs and forks the inherited source", async () => {
    const world = demoWorld();
    const parentLines = twoTurnLines("parent").slice(0, 4);
    const childLines = twoTurnLines("child").slice(0, 4).map((entry) => entry.type === "item.completed" && entry.item.type === "assistant_message" ? { ...entry, item: { ...entry.item, text: "Child answer" } } : entry);
    const parent = makeCard("parent");
    const child = makeCard("child", { forkedFrom: { threadId: "parent", epoch: world.epoch, seq: 4, runId: "r-1" } });
    world.threads.parent = { card: parent, lines: parentLines };
    world.threads.child = { card: child, lines: childLines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    const onForkFromRun = vi.fn().mockResolvedValue(undefined);
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const stop = client.watchThread("child");
    await vi.waitFor(() => expect(client.getSnapshot().state.threads.child?.caughtUp).toBe(true));
    await act(async () => {
      root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(V1ThreadTimeline, { threadId: "child", lines: childLines, streaming: {}, cwd: "/repo", onOpenThread: vi.fn(), onForkFromRun }) } as Parameters<typeof HostProvider>[0]));
    });
    expect(container.textContent).toContain("First answer");
    expect(container.textContent).toContain("Child answer");
    const buttons = container.querySelectorAll<HTMLButtonElement>('button[aria-label="Fork from this response"]');
    expect(buttons.length).toBe(2);
    await act(async () => { buttons[0]!.click(); });
    expect(onForkFromRun).toHaveBeenCalledWith(expect.objectContaining({ sourceThreadId: "parent", runId: "r-1" }));
    stop();
  });

  it.each([
    { path: "directly", isGitRepo: false },
    { path: "through the same-worktree menu", isGitRepo: true },
  ])("forks a remote child's first prompt from its inherited parent run $path", async ({ isGitRepo }) => {
    const world = demoWorld();
    const machine = { nodeId: "node-remote", name: "Remote Mac" };
    const parent = makeCard("parent", { machine });
    const child = makeCard("child", {
      machine,
      forkedFrom: { threadId: parent.id, epoch: world.epoch, seq: 8, runId: "r-2" },
    });
    const threadId = threadKey(child.id, machine);
    const prompt = "Continue from the second answer";
    const at = "2026-12-01T00:00:20.000Z";
    const lines = [
      makeLine(1, at, { type: "input.accepted", inputId: "in-3", text: prompt, from: { kind: "user" }, mode: "followup", clientRequestId: "in-3" }),
      makeLine(2, at, { type: "run.started", runId: "r-3", inputIds: ["in-3"], generation: 1, engineRef: null }),
      makeLine(3, at, { type: "run.finished", runId: "r-3", outcome: "completed" }),
    ];
    world.threads[parent.id] = { card: parent, lines: twoTurnLines(parent.id) };
    world.threads[child.id] = { card: child, lines };
    const fake = new FakeHost(world, { connect: "open" });
    fake.serveRemoteCheckpoints();
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const onOpenThread = vi.fn();
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const stop = client.watchThread(threadId);
    onTestFinished(() => {
      stop();
      __resetComposerDraftStoreForTests({ clearStorage: true });
    });
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[threadId]?.caughtUp).toBe(true));
    await act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1ThreadTimeline threadId={threadId} lines={lines} streaming={{}} cwd="/repo" isGitRepo={isGitRepo} onOpenThread={onOpenThread} />
        </HostProvider>,
      );
    });
    expect(container.textContent).toContain("Second answer");
    const row = [...container.querySelectorAll('[data-message-role="user"]')].find((el) => el.textContent?.includes(prompt));
    const fork = row?.querySelector<HTMLButtonElement>("[data-user-message-fork]");
    expect(fork).toBeTruthy();
    const command = vi.spyOn(client, "command");
    await act(async () => { fork!.click(); });
    if (isGitRepo) {
      const same = container.querySelector<HTMLButtonElement>('[data-turn-fork-option="same"]');
      expect(same).not.toBeNull();
      expect(command).not.toHaveBeenCalled();
      await act(async () => { same!.click(); });
    } else {
      expect(container.querySelector("[data-turn-fork-menu]")).toBeNull();
    }
    expect.soft(command).toHaveBeenCalledExactlyOnceWith({ type: "fork_thread", threadId: threadKey(parent.id, machine), runId: "r-2" });
    const forkId = (await command.mock.results[0]!.value).value!.threadId!;
    const forkKey = threadKey(forkId, machine);
    expect.soft(onOpenThread).toHaveBeenCalledExactlyOnceWith(forkKey);
    expect(getComposerDraft(composerDraftKeyForThread(forkKey)).text).toBe(prompt);
  });

  it("announces missing inherited history", async () => {
    const world = demoWorld();
    const child = makeCard("child-missing", { forkedFrom: { threadId: "missing", epoch: world.epoch, seq: 4, runId: "r-1" } });
    const childLines = [makeLine(1, "2026-12-01T00:00:00Z", { type: "run.finished", runId: "child", outcome: "completed" })];
    world.threads[child.id] = { card: child, lines: childLines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const stop = client.watchThread(child.id);
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[child.id]?.caughtUp).toBe(true));
    await act(async () => {
      root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId: child.id, lines: childLines, streaming: {}, onOpenThread: vi.fn() }) }) } as Parameters<typeof HostProvider>[0]));
    });
    expect(container.querySelector('[role="status"]')?.textContent).toContain("inherited history is unavailable");
    stop();
  });

  it("retains loaded inherited rows and announces deletion between pages", async () => {
    const world = demoWorld();
    const at = "2026-12-01T00:00:00Z";
    const parent = makeCard("paged-parent");
    const child = makeCard("paged-child", { forkedFrom: { threadId: parent.id, epoch: world.epoch, seq: 501, runId: "r" } });
    const parentLines: LogLine[] = [
      makeLine(1, at, { type: "input.accepted", inputId: "i", text: "retained question", from: { kind: "user" }, mode: "followup", clientRequestId: "i" } as unknown as Parameters<typeof makeLine>[2]),
      makeLine(2, at, { type: "run.started", runId: "r", inputIds: ["i"], generation: 1, engineRef: null }),
      ...Array.from({ length: 497 }, (_, i) => makeLine(i + 3, at, { type: "thread.changed" })),
      makeLine(500, at, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem(parent.id, "r", "answer", at, { type: "assistant_message", messageId: "answer", text: "retained answer", streaming: false }) }),
      makeLine(501, at, { type: "run.finished", runId: "r", outcome: "completed" }),
    ];
    const childLines = [makeLine(1, at, { type: "run.finished", runId: "child", outcome: "completed" })];
    world.threads[parent.id] = { card: parent, lines: parentLines };
    world.threads[child.id] = { card: child, lines: childLines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const stop = client.watchThread(child.id);
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[child.id]?.inherited?.nextCursor).toBeDefined());
    await act(async () => { root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId: child.id, lines: childLines, streaming: {}, onOpenThread: vi.fn() }) }) } as Parameters<typeof HostProvider>[0])); });
    expect(container.textContent).toContain("retained answer");
    delete world.threads[parent.id];
    await act(async () => { client.readOlder(child.id); await vi.waitFor(() => expect(client.getSnapshot().state.threads[child.id]?.inherited?.status).toBe("incomplete")); });
    expect(container.querySelector('[role="status"]')?.textContent).toContain("inherited history is unavailable");
    expect(container.textContent).toContain("retained answer");
    stop();
  });

  it("opens an inherited tool row and reads its original source despite child id collisions", async () => {
    const world = demoWorld();
    const t = "2026-12-01T00:00:00Z";
    const tool = (threadId: string, output: string | null) => makeItem(threadId, "r-1", "tool", t, { type: "command_execution", input: "cat example.txt", exitCode: 0, output, outputOmitted: output === null });
    const lines = (threadId: string) => [
      makeLine(1, t, { type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t, { type: "item.completed", runId: "r-1", engineLocator: null, item: tool(threadId, null) }),
      makeLine(3, t, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    ];
    const parent = makeCard("detail-parent");
    const child = makeCard("detail-child", { forkedFrom: { threadId: parent.id, epoch: world.epoch, seq: 3, runId: "r-1" } });
    const childLines = lines(child.id);
    world.threads[parent.id] = { card: parent, lines: lines(parent.id), details: { tool: tool(parent.id, "PARENT_DETAIL") } };
    world.threads[child.id] = { card: child, lines: childLines, details: { tool: tool(child.id, "CHILD_DETAIL") } };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const stop = client.watchThread(child.id);
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[child.id]?.caughtUp).toBe(true));
    await act(async () => {
      root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId: child.id, lines: childLines, streaming: {}, onOpenThread: vi.fn() }) }) } as Parameters<typeof HostProvider>[0]));
    });
    await act(async () => { for (const button of container.querySelectorAll<HTMLButtonElement>('button[aria-expanded="false"]')) button.click(); });
    const rows = container.querySelectorAll<HTMLElement>('[data-v2-item-type="command_execution"]');
    expect(rows).toHaveLength(2);
    await act(async () => { rows[0]!.click(); });
    await vi.waitFor(() => expect(fake.received).toContainEqual(expect.objectContaining({ type: "get_turn_item", threadId: parent.id, itemId: "tool", runId: "r-1" })));
    await vi.waitFor(() => expect(container.textContent).toContain("PARENT_DETAIL"));
    expect(container.textContent).not.toContain("CHILD_DETAIL");
    stop();
  });

  it("offers retry only for the child and passes the original run id", async () => {
    const world = demoWorld();
    const at = "2026-12-01T00:00:00Z";
    const failed = (threadId: string) => makeLine(1, at, { type: "item.completed", runId: "prep", engineLocator: null, item: { ...makeItem(threadId, "prep", "failure", at, { type: "workspace_preparation", error: `${threadId} failed`, canRetry: true, log: "preparation log" }), status: "failed" } });
    const parent = makeCard("retry-parent");
    const child = makeCard("retry-child", { forkedFrom: { threadId: parent.id, epoch: world.epoch, seq: 1, runId: null } });
    const childLines = [failed(child.id)];
    world.threads[parent.id] = { card: parent, lines: [failed(parent.id)] };
    world.threads[child.id] = { card: child, lines: childLines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    const retry = vi.fn();
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const stop = client.watchThread(child.id);
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[child.id]?.caughtUp).toBe(true));
    await act(async () => {
      root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId: child.id, lines: childLines, streaming: {}, onOpenThread: vi.fn(), onRetryWorkspacePreparation: retry }) }) } as Parameters<typeof HostProvider>[0]));
    });
    await act(async () => { for (const button of container.querySelectorAll<HTMLButtonElement>('button[aria-expanded="false"]')) button.click(); });
    const buttons = [...container.querySelectorAll("button")].filter((button) => button.textContent?.trim() === "Retry");
    expect(buttons).toHaveLength(1);
    await act(async () => { buttons[0]!.click(); });
    expect(retry).toHaveBeenCalledWith("prep");
    stop();
  });

  it("shows only the child's setup refusal in forked history and submits its skip action", async () => {
    const world = demoWorld();
    const at = "2026-12-01T00:00:00Z";
    const failed = (threadId: string) => makeLine(1, at, { type: "item.completed", runId: "prep", engineLocator: null, item: { ...makeItem(threadId, "prep", "failure", at, { type: "workspace_preparation", error: "approval needed", canRetry: true, reason: "setup_script", setupScriptApproval: { name: threadId, command: "make setup", digest: "a".repeat(64) } } as never), status: "failed" } });
    const parent = makeCard("setup-parent");
    const child = makeCard("setup-child", { forkedFrom: { threadId: parent.id, epoch: world.epoch, seq: 1, runId: null } });
    const childLines = [failed(child.id)];
    world.threads[parent.id] = { card: parent, lines: [failed(parent.id)] };
    world.threads[child.id] = { card: child, lines: childLines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    const skip = vi.fn().mockResolvedValue(undefined);
    const cancel = vi.fn().mockResolvedValue(undefined);
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const stop = client.watchThread(child.id);
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[child.id]?.inherited?.status).toBe("resolved"));
    await act(async () => {
      root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId: child.id, lines: childLines, streaming: {}, onOpenThread: vi.fn(), onSkipSetup: skip, onCancelSetup: cancel, setupWorkspace: { worktreePath: "/repo/worktree", branch: "feature/test" } }) }) } as Parameters<typeof HostProvider>[0]));
    });
    await act(async () => { for (const button of container.querySelectorAll<HTMLButtonElement>('button[aria-expanded="false"]')) button.click(); });
    const cards = container.querySelectorAll('[data-setup-refusal]');
    expect(cards).toHaveLength(1);
    expect(cards[0]!.textContent).toContain("setup-child");
    const button = [...cards[0]!.querySelectorAll("button")].find((b) => b.textContent === "Start without setup")!;
    await act(async () => { button.click(); });
    expect(skip).toHaveBeenCalledExactlyOnceWith("prep");
    expect(cards[0]!.textContent).toContain("/repo/worktree");
    expect(cards[0]!.textContent).toContain("feature/test");
    const deleteButton = [...cards[0]!.querySelectorAll("button")].find((b) => b.textContent === "Delete thread")!;
    await act(async () => { deleteButton.click(); });
    expect(cancel).toHaveBeenCalledExactlyOnceWith("prep");
    await act(async () => {
      root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId: child.id, lines: childLines, streaming: {}, onOpenThread: vi.fn(), onSkipSetup: null }) }) } as Parameters<typeof HostProvider>[0]));
    });
    expect(container.querySelector('[data-setup-refusal]')?.textContent).toContain("Open this thread on its host machine");
    expect([...container.querySelectorAll("button")].some((b) => b.textContent === "Start without setup")).toBe(false);
    stop();
  });

  it("keeps a child's changed-file action on the child's original run", async () => {
    const world = demoWorld();
    const at = "2026-12-01T00:00:00Z";
    const changes = (threadId: string, fileName: string) => [
      makeLine(1, at, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, at, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem(threadId, "r", "edit", at, { type: "file_change", fileName, additions: 1, deletions: 0 }) }),
      makeLine(3, at, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem(threadId, "r", "answer", at, { type: "assistant_message", messageId: "answer", text: `${threadId} answer`, streaming: false }) }),
      makeLine(4, at, { type: "run.finished", runId: "r", outcome: "completed" }),
    ];
    const parent = makeCard("diff-parent");
    const child = makeCard("diff-child", { forkedFrom: { threadId: parent.id, epoch: world.epoch, seq: 4, runId: "r" } });
    const childLines = changes(child.id, "/repo/child.txt");
    world.threads[parent.id] = { card: parent, lines: changes(parent.id, "/repo/parent.txt") };
    world.threads[child.id] = { card: child, lines: childLines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    const openDiff = vi.fn();
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const stop = client.watchThread(child.id);
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[child.id]?.caughtUp).toBe(true));
    await act(async () => {
      root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId: child.id, lines: childLines, streaming: {}, cwd: "/repo", onOpenThread: vi.fn(), onOpenTurnDiff: openDiff }) }) } as Parameters<typeof HostProvider>[0]));
    });
    expect(container.querySelector('[data-changed-files-state="collapsed"]')).not.toBeNull();
    expect(container.querySelector('[data-changed-file-row="child.txt"]')).toBeNull();
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-changed-files-header] button')!.click();
    });
    const changed = container.querySelector<HTMLElement>('[data-changed-file-row="child.txt"]');
    expect(changed).not.toBeNull();
    expect(container.querySelector('[data-changed-file-row="parent.txt"]')).toBeNull();
    await act(async () => { changed!.click(); });
    expect(openDiff).toHaveBeenCalledWith("r", "child.txt");
    stop();
  });

  it("keeps colliding tool decorations attached to their own source", async () => {
    const world = demoWorld();
    const at = "2026-12-01T00:00:00Z";
    const rows = (threadId: string, path: string) => [
      makeLine(1, at, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, at, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem(threadId, "r", "call", at, { type: "dynamic_tool", toolName: "mcp__goat__goat_run", input: { code: "return 1" }, outputMeta: { innerCalls: [{ path, status: "completed", summary: path }] } }) }),
      makeLine(3, at, { type: "run.finished", runId: "r", outcome: "completed" }),
    ];
    const parent = makeCard("decor-parent");
    const child = makeCard("decor-child", { forkedFrom: { threadId: parent.id, epoch: world.epoch, seq: 3, runId: "r" } });
    const childLines = rows(child.id, "child.operation");
    world.threads[parent.id] = { card: parent, lines: rows(parent.id, "parent.operation") };
    world.threads[child.id] = { card: child, lines: childLines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const stop = client.watchThread(child.id);
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[child.id]?.caughtUp).toBe(true));
    await act(async () => { root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId: child.id, lines: childLines, streaming: {}, onOpenThread: vi.fn() }) }) } as Parameters<typeof HostProvider>[0])); });
    await act(async () => { for (const button of container.querySelectorAll<HTMLButtonElement>('button[aria-expanded="false"]')) button.click(); });
    const toolRows = container.querySelectorAll<HTMLElement>('[data-v2-item-type="dynamic_tool"]');
    expect(toolRows).toHaveLength(2);
    await act(async () => { toolRows[0]!.click(); toolRows[1]!.click(); });
    expect(toolRows[0]!.textContent).toContain("parent.operation");
    expect(toolRows[0]!.textContent).not.toContain("child.operation");
    expect(toolRows[1]!.textContent).toContain("child.operation");
    expect(toolRows[1]!.textContent).not.toContain("parent.operation");
    stop();
  });

  it("forks directly without opening a menu when the thread has no git repo or project", async () => {
    const world = demoWorld();
    const lines = twoTurnLines("t-fork-direct");
    const card = makeCard("t-fork-direct", { projectId: null, workspace: null });
    installPalettePort({ activeThreadId: card.id } as PaletteHostPort);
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
        } as Parameters<typeof HostProvider>[0]),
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

  it("FakeHost resolves inherited lines by reference through the fork boundary", async () => {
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
    expect(forkedThread.lines.map((l) => l.type)).toEqual(["thread.created"]);
    const stop = client.watchThread(forkedId);
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[forkedId]?.caughtUp).toBe(true));
    const inherited = client.getSnapshot().state.threads[forkedId]!.inherited!;
    expect(inherited.segments).toHaveLength(1);
    expect(inherited.segments[0]!.lines).toEqual(lines.slice(0, 4));
    expect(inherited.segments[0]!.lines.some((l) => "runId" in l && l.runId === "r-2")).toBe(false);
    stop();
  });
});
