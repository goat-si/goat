// @vitest-environment jsdom
import { act, createElement, type ComponentProps } from "react";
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
        h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index })),
      ),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : props.ListFooterComponent ?? null,
    );
  },
}));

import { ThreadId } from "@goat2/contracts";
import { canForkProjectedAssistantItem } from "@goat2/client/runtime/state/threadWorkflows";
import type { ThreadCard, TurnItem } from "@goat2/contracts-rs";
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

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver { observe() {} unobserve() {} disconnect() {} };
}
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  const noop = () => {};
  window.matchMedia = () =>
    ({ matches: false, media: "", onchange: null, addListener: noop, removeListener: noop, addEventListener: noop, removeEventListener: noop, dispatchEvent: () => false }) as MediaQueryList;
}

const AT = "2026-12-01T00:00:00.000Z";
const NOW = new Date(AT);

const ev = (seq: number, at: string, payload: Record<string, unknown>): LogLine =>
  makeLine(seq, at, payload as Parameters<typeof makeLine>[2]);

function makeCard(id: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return {
    ...base,
    id,
    kind: "user",
    projectId: "proj-1",
    sideChatOf: undefined,
    workspace: { mode: "local", root: "/repo", worktreePath: null, branch: "main", baseRef: null, managed: false, preparation: null },
    ...overrides,
  } as unknown as ThreadCard;
}

function turnLines(threadId: string, seq: number, idx: number, tStart: string, tEnd: string, question: string, answer: string): LogLine[] {
  const inputId = `in-${idx}`;
  const runId = `r-${idx}`;
  const msgId = `asst-${idx}`;
  return [
    ev(seq, tStart, { type: "input.accepted", inputId, text: question, from: { kind: "user" }, mode: "steer" }),
    ev(seq + 1, tStart, { type: "run.started", runId, inputIds: [inputId], generation: 1, engineRef: null }),
    ev(seq + 2, tEnd, {
      type: "item.completed",
      runId,
      engineLocator: null,
      item: makeItem(threadId, runId, msgId, tEnd, { type: "assistant_message", messageId: msgId, text: answer, streaming: false }),
    }),
    ev(seq + 3, tEnd, { type: "run.finished", runId, outcome: "completed" }),
  ];
}

function twoTurnLines(threadId: string): LogLine[] {
  return [
    ...turnLines(threadId, 1, 1, "2026-12-01T00:00:00.000Z", "2026-12-01T00:00:05.000Z", "First question", "First answer"),
    ...turnLines(threadId, 5, 2, "2026-12-01T00:00:10.000Z", "2026-12-01T00:00:15.000Z", "Second question", "Second answer"),
  ];
}

type WorldThreadEntry = { card: ThreadCard; lines: LogLine[]; details?: Record<string, TurnItem> };

async function openHost(
  setup: (world: ReturnType<typeof demoWorld>) => Record<string, WorldThreadEntry>,
  options?: { watch?: string; waitUntil?: (client: HostClient) => void; remoteCheckpoints?: boolean },
) {
  const world = demoWorld();
  Object.assign(world.threads, setup(world));
  const fake = new FakeHost(world, { connect: "open" });
  if (options?.remoteCheckpoints) fake.serveRemoteCheckpoints();
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
  if (options?.watch) {
    const stop = client.watchThread(options.watch);
    onTestFinished(() => stop());
    await vi.waitFor(() => {
      if (options.waitUntil) options.waitUntil(client);
      else expect(client.getSnapshot().state.threads[options.watch!]?.caughtUp).toBe(true);
    });
  }
  return { world, fake, client };
}

describe("Turn Fork (v2ItemSupport + onForkFromRun + TurnForkMenu + FakeHost)", () => {
  beforeAll(async () => { await DeferredTurnForkMenu.preload(); });

  let container: HTMLDivElement;
  let root: Root;

  const hostValue = (client: HostClient) => ({ client, now: () => NOW, desktop: false, build: null });

  const renderTimeline = async (
    client: HostClient,
    props: Partial<ComponentProps<typeof V1ThreadTimeline>> & { threadId: string; lines: LogLine[] },
    options?: { i18n?: boolean },
  ) => {
    const timeline = createElement(V1ThreadTimeline, { streaming: {}, onOpenThread: vi.fn(), ...props });
    const inner = options?.i18n ? createElement(V1I18n, null, timeline) : timeline;
    await act(async () => {
      root.render(createElement(HostProvider, { value: hostValue(client) } as Parameters<typeof HostProvider>[0], inner));
    });
  };

  const expandCollapsed = async () => {
    await act(async () => {
      for (const button of container.querySelectorAll<HTMLButtonElement>('button[aria-expanded="false"]')) button.click();
    });
  };

  beforeEach(() => {
    container = document.createElement("div");
    container.style.height = "600px";
    document.body.appendChild(container);
    root = createRoot(container);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(function (this: HTMLElement) { return Number.parseFloat(this.style.height) || 600; });
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) { return Number.parseFloat(this.style.height) || 60; });
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(600);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const height = Number.parseFloat(this.style.height) || 60;
      return { width: 600, height, top: 0, left: 0, bottom: height, right: 600, x: 0, y: 0, toJSON: () => ({}) } as DOMRect;
    });
  });

  afterEach(async () => {
    installPalettePort(null);
    await act(async () => { root.unmount(); });
    container.remove();
    vi.restoreAllMocks();
  });

  it("useV2ItemSupport enables fork on connected user threads and disables on bots, side chats, and offline", async () => {
    const { client } = await openHost(() => ({
      "t-user": { card: makeCard("t-user"), lines: twoTurnLines("t-user") },
      "t-bot": { card: makeCard("t-bot", { kind: "bot", botId: "main" }), lines: twoTurnLines("t-bot") },
      "t-side": { card: makeCard("t-side", { sideChatOf: "t-user" }), lines: twoTurnLines("t-side") },
    }));

    const projected = projectGoat2Lines("t-user", twoTurnLines("t-user"));
    const assistantItem = projected.visibleTurnItems.find((p) => p.item.type === "assistant_message")!;
    let canForkResult = false;
    function Probe({ threadId }: { readonly threadId: string }) {
      const support = useV2ItemSupport({ environmentId: GOAT2_ENVIRONMENT_ID, sourceThreadId: ThreadId.make(threadId), sourceItemId: assistantItem.sourceItemId });
      canForkResult = canForkProjectedAssistantItem({ projectedItem: assistantItem, capabilities: support.providerSession?.capabilities });
      return null;
    }

    const renderProbe = async (activeClient: HostClient, threadId: string, withContext = false) => {
      const child = withContext
        ? createElement(TimelineThreadContext.Provider, { value: threadId }, createElement(Probe, { threadId }))
        : createElement(Probe, { threadId });
      await act(async () => {
        root.render(createElement(HostProvider, { value: hostValue(activeClient) } as Parameters<typeof HostProvider>[0], child));
      });
    };

    await renderProbe(client, "t-user", true);
    await vi.waitFor(() => expect(canForkResult).toBe(true));

    await renderProbe(client, "t-bot");
    expect(canForkResult).toBe(false);

    await renderProbe(client, "t-side");
    expect(canForkResult).toBe(false);

    const offlineClient = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    await renderProbe(offlineClient, "t-user");
    expect(canForkResult).toBe(false);
  });

  it("V2ItemInspector activates Roll back button for ready checkpoint items via useV2ItemSupport", async () => {
    const checkpointLines: LogLine[] = [
      ev(1, AT, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: makeItem("t-ckpt", "r-1", "ckpt-item-1", AT, {
          type: "checkpoint",
          checkpointId: "ckpt-1",
          scopeId: "scope-1",
          status: "completed",
          files: [{ path: "src/a.ts", kind: "modified", additions: 3, deletions: 1 }],
        }),
      }),
    ];
    const ckptItem = projectGoat2Lines("t-ckpt", checkpointLines).visibleTurnItems.find((p) => p.item.type === "checkpoint");
    expect(ckptItem).toBeDefined();
    const onRollbackCheckpoint = vi.fn();

    await act(async () => {
      root.render(
        createElement(
          TimelineProjectedItemsContext.Provider,
          { value: new Map([[ckptItem!.sourceItemId, ckptItem!]]) },
          createElement(V2ItemInspector, {
            environmentId: GOAT2_ENVIRONMENT_ID,
            projectedItem: ckptItem!,
            onOpenThread: vi.fn(),
            onRollbackCheckpoint,
            onImageExpand: vi.fn(),
          }),
        ),
      );
    });

    const rollbackBtn = [...container.querySelectorAll("button")].find((b) => b.textContent?.includes("Roll back"));
    expect(rollbackBtn).toBeDefined();
    act(() => rollbackBtn!.click());
    expect(onRollbackCheckpoint).toHaveBeenCalledWith({ checkpointId: "ckpt-1", scopeId: "scope-1" });
  });

  it("opens TurnForkMenu on completed assistant response, forks in same/new worktree, navigates, and handles errors", async () => {
    const lines = twoTurnLines("t-fork-ui");
    installPalettePort({ activeThreadId: "t-fork-ui" } as PaletteHostPort);
    const { client } = await openHost(() => ({ "t-fork-ui": { card: makeCard("t-fork-ui"), lines } }));
    vi.spyOn(client, "vcsDiff").mockResolvedValue({ scope: "turn", state: "ready", files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns: [] });
    const commandSpy = vi.spyOn(client, "command");
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-1");
    const onOpenThread = vi.fn();

    await renderTimeline(client, { threadId: "t-fork-ui", lines, cwd: "/repo", onOpenThread });
    const forkButtons = container.querySelectorAll<HTMLButtonElement>('button[aria-label="Fork from this response"]');
    expect(forkButtons.length).toBeGreaterThanOrEqual(1);

    await act(async () => { forkButtons[0]!.click(); });
    await vi.waitFor(() => expect(container.querySelector('[role="menu"][data-turn-fork-menu]')).not.toBeNull());
    const menu = container.querySelector('[role="menu"][data-turn-fork-menu]');
    expect(menu?.textContent).toContain("Fork from here");
    expect(menu?.textContent).toContain("Fork from here in new worktree");

    // Escape dismisses menu.
    await act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
    expect(container.querySelector("[data-turn-fork-menu]")).toBeNull();

    // Same worktree fork.
    await act(async () => { forkButtons[0]!.click(); });
    const sameBtn = container.querySelector<HTMLButtonElement>('[data-turn-fork-option="same"]');
    expect(sameBtn).not.toBeNull();
    await act(async () => { sameBtn!.click(); });
    await vi.waitFor(() => expect(onOpenThread).toHaveBeenCalledTimes(1));
    expect(commandSpy).toHaveBeenCalledWith({ type: "fork_thread", threadId: "t-fork-ui", runId: "r-1" });
    expect(onOpenThread.mock.calls[0]![0] as string).toMatch(/^fork-/);

    // New worktree fork.
    await act(async () => { forkButtons[0]!.click(); });
    await act(async () => { container.querySelector<HTMLButtonElement>('[data-turn-fork-option="worktree"]')!.click(); });
    await vi.waitFor(() => expect(onOpenThread).toHaveBeenCalledTimes(2));
    expect(commandSpy).toHaveBeenCalledWith({ type: "fork_thread", threadId: "t-fork-ui", runId: "r-1", worktree: { includeUncommitted: true } });

    // Error toast when fork_thread fails.
    commandSpy.mockResolvedValueOnce({
      type: "command_result",
      reqId: "req-err",
      ok: false,
      error: { code: "internal", reason: "internal", message: "Worktree creation failed", retryable: false },
    });
    await act(async () => { forkButtons[0]!.click(); });
    await act(async () => { container.querySelector<HTMLButtonElement>('[data-turn-fork-option="same"]')!.click(); });
    await vi.waitFor(() =>
      expect(toastSpy).toHaveBeenCalledWith(expect.objectContaining({ type: "error", title: "Could not fork thread", description: "Worktree creation failed" })),
    );
  });

  it("renders colliding inherited and child runs and forks the inherited source", async () => {
    const parentLines = twoTurnLines("parent").slice(0, 4);
    const childLines = twoTurnLines("child").slice(0, 4).map((e) =>
      e.type === "item.completed" && e.item.type === "assistant_message" ? { ...e, item: { ...e.item, text: "Child answer" } } : e,
    );
    const { client } = await openHost(
      (world) => ({
        parent: { card: makeCard("parent"), lines: parentLines },
        child: { card: makeCard("child", { forkedFrom: { threadId: "parent", epoch: world.epoch, seq: 4, runId: "r-1" } }), lines: childLines },
      }),
      { watch: "child" },
    );
    const onForkFromRun = vi.fn().mockResolvedValue(undefined);
    await renderTimeline(client, { threadId: "child", lines: childLines, cwd: "/repo", onForkFromRun });
    expect(container.textContent).toContain("First answer");
    expect(container.textContent).toContain("Child answer");
    const buttons = container.querySelectorAll<HTMLButtonElement>('button[aria-label="Fork from this response"]');
    expect(buttons).toHaveLength(2);
    await act(async () => { buttons[0]!.click(); });
    expect(onForkFromRun).toHaveBeenCalledWith(expect.objectContaining({ sourceThreadId: "parent", runId: "r-1" }));
  });

  it.each([
    { path: "directly", isGitRepo: false },
    { path: "through the same-worktree menu", isGitRepo: true },
  ])("forks a remote child's first prompt from its inherited parent run $path", async ({ isGitRepo }) => {
    const machine = { nodeId: "node-remote", name: "Remote Mac" };
    const threadId = threadKey("child", machine);
    const prompt = "Continue from the second answer";
    const at = "2026-12-01T00:00:20.000Z";
    const lines = [
      ev(1, at, { type: "input.accepted", inputId: "in-3", text: prompt, from: { kind: "user" }, mode: "followup", clientRequestId: "in-3" }),
      ev(2, at, { type: "run.started", runId: "r-3", inputIds: ["in-3"], generation: 1, engineRef: null }),
      ev(3, at, { type: "run.finished", runId: "r-3", outcome: "completed" }),
    ];
    onTestFinished(() => __resetComposerDraftStoreForTests({ clearStorage: true }));
    const { client } = await openHost(
      (world) => ({
        parent: { card: makeCard("parent", { machine }), lines: twoTurnLines("parent") },
        child: { card: makeCard("child", { machine, forkedFrom: { threadId: "parent", epoch: world.epoch, seq: 8, runId: "r-2" } }), lines },
      }),
      { watch: threadId, remoteCheckpoints: true },
    );
    const onOpenThread = vi.fn();
    await renderTimeline(client, { threadId, lines, cwd: "/repo", isGitRepo, onOpenThread });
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
    expect.soft(command).toHaveBeenCalledExactlyOnceWith({ type: "fork_thread", threadId: threadKey("parent", machine), runId: "r-2" });
    const forkId = (await command.mock.results[0]!.value).value!.threadId!;
    const forkKey = threadKey(forkId, machine);
    expect.soft(onOpenThread).toHaveBeenCalledExactlyOnceWith(forkKey);
    expect(getComposerDraft(composerDraftKeyForThread(forkKey)).text).toBe(prompt);
  });

  it("announces missing inherited history", async () => {
    const childLines = [ev(1, AT, { type: "run.finished", runId: "child", outcome: "completed" })];
    const { client } = await openHost(
      (world) => ({
        "child-missing": { card: makeCard("child-missing", { forkedFrom: { threadId: "missing", epoch: world.epoch, seq: 4, runId: "r-1" } }), lines: childLines },
      }),
      { watch: "child-missing" },
    );
    await renderTimeline(client, { threadId: "child-missing", lines: childLines }, { i18n: true });
    expect(container.querySelector('[role="status"]')?.textContent).toContain("inherited history is unavailable");
  });

  it("retains loaded inherited rows and announces deletion between pages", async () => {
    const parentLines: LogLine[] = [
      ev(1, AT, { type: "input.accepted", inputId: "i", text: "retained question", from: { kind: "user" }, mode: "followup", clientRequestId: "i" }),
      ev(2, AT, { type: "run.started", runId: "r", inputIds: ["i"], generation: 1, engineRef: null }),
      ...Array.from({ length: 497 }, (_, i) => ev(i + 3, AT, { type: "thread.changed" })),
      ev(500, AT, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem("paged-parent", "r", "answer", AT, { type: "assistant_message", messageId: "answer", text: "retained answer", streaming: false }) }),
      ev(501, AT, { type: "run.finished", runId: "r", outcome: "completed" }),
    ];
    const childLines = [ev(1, AT, { type: "run.finished", runId: "child", outcome: "completed" })];
    const { world, client } = await openHost(
      (w) => ({
        "paged-parent": { card: makeCard("paged-parent"), lines: parentLines },
        "paged-child": { card: makeCard("paged-child", { forkedFrom: { threadId: "paged-parent", epoch: w.epoch, seq: 501, runId: "r" } }), lines: childLines },
      }),
      { watch: "paged-child", waitUntil: (c) => expect(c.getSnapshot().state.threads["paged-child"]?.inherited?.nextCursor).toBeDefined() },
    );
    await renderTimeline(client, { threadId: "paged-child", lines: childLines }, { i18n: true });
    expect(container.textContent).toContain("retained answer");

    delete world.threads["paged-parent"];
    await act(async () => {
      client.readOlder("paged-child");
      await vi.waitFor(() => expect(client.getSnapshot().state.threads["paged-child"]?.inherited?.status).toBe("incomplete"));
    });
    expect(container.querySelector('[role="status"]')?.textContent).toContain("inherited history is unavailable");
    expect(container.textContent).toContain("retained answer");
  });

  it("opens an inherited tool row and reads its original source despite child id collisions", async () => {
    const tool = (threadId: string, output: string | null) =>
      makeItem(threadId, "r-1", "tool", AT, { type: "command_execution", input: "cat example.txt", exitCode: 0, output, outputOmitted: output === null });
    const linesFor = (threadId: string) => [
      ev(1, AT, { type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null }),
      ev(2, AT, { type: "item.completed", runId: "r-1", engineLocator: null, item: tool(threadId, null) }),
      ev(3, AT, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    ];
    const childLines = linesFor("detail-child");
    const { fake, client } = await openHost(
      (w) => ({
        "detail-parent": { card: makeCard("detail-parent"), lines: linesFor("detail-parent"), details: { tool: tool("detail-parent", "PARENT_DETAIL") } },
        "detail-child": { card: makeCard("detail-child", { forkedFrom: { threadId: "detail-parent", epoch: w.epoch, seq: 3, runId: "r-1" } }), lines: childLines, details: { tool: tool("detail-child", "CHILD_DETAIL") } },
      }),
      { watch: "detail-child" },
    );
    await renderTimeline(client, { threadId: "detail-child", lines: childLines }, { i18n: true });
    await expandCollapsed();
    const rows = container.querySelectorAll<HTMLElement>('[data-v2-item-type="command_execution"]');
    expect(rows).toHaveLength(2);
    await act(async () => { rows[0]!.click(); });
    await vi.waitFor(() => expect(fake.received).toContainEqual(expect.objectContaining({ type: "get_turn_item", threadId: "detail-parent", itemId: "tool", runId: "r-1" })));
    await vi.waitFor(() => expect(container.textContent).toContain("PARENT_DETAIL"));
    expect(container.textContent).not.toContain("CHILD_DETAIL");
  });

  it("offers retry only for the child and passes the original run id", async () => {
    const failed = (threadId: string) =>
      ev(1, AT, { type: "item.completed", runId: "prep", engineLocator: null, item: { ...makeItem(threadId, "prep", "failure", AT, { type: "workspace_preparation", error: `${threadId} failed`, canRetry: true, log: "preparation log" }), status: "failed" } });
    const childLines = [failed("retry-child")];
    const { client } = await openHost(
      (w) => ({
        "retry-parent": { card: makeCard("retry-parent"), lines: [failed("retry-parent")] },
        "retry-child": { card: makeCard("retry-child", { forkedFrom: { threadId: "retry-parent", epoch: w.epoch, seq: 1, runId: null } }), lines: childLines },
      }),
      { watch: "retry-child" },
    );
    const retry = vi.fn();
    await renderTimeline(client, { threadId: "retry-child", lines: childLines, onRetryWorkspacePreparation: retry }, { i18n: true });
    await expandCollapsed();
    const buttons = [...container.querySelectorAll("button")].filter((b) => b.textContent?.trim() === "Retry");
    expect(buttons).toHaveLength(1);
    await act(async () => { buttons[0]!.click(); });
    expect(retry).toHaveBeenCalledWith("prep");
  });

  it("shows only the child's setup refusal in forked history and submits its skip action", async () => {
    const failed = (threadId: string) =>
      ev(1, AT, { type: "item.completed", runId: "prep", engineLocator: null, item: { ...makeItem(threadId, "prep", "failure", AT, { type: "workspace_preparation", error: "approval needed", canRetry: true, reason: "setup_script", setupScriptApproval: { name: threadId, command: "make setup", digest: "a".repeat(64) } } as never), status: "failed" } });
    const childLines = [failed("setup-child")];
    const { client } = await openHost(
      (w) => ({
        "setup-parent": { card: makeCard("setup-parent"), lines: [failed("setup-parent")] },
        "setup-child": { card: makeCard("setup-child", { forkedFrom: { threadId: "setup-parent", epoch: w.epoch, seq: 1, runId: null } }), lines: childLines },
      }),
      { watch: "setup-child", waitUntil: (c) => expect(c.getSnapshot().state.threads["setup-child"]?.inherited?.status).toBe("resolved") },
    );
    const skip = vi.fn().mockResolvedValue(undefined);
    const cancel = vi.fn().mockResolvedValue(undefined);
    await renderTimeline(
      client,
      { threadId: "setup-child", lines: childLines, onSkipSetup: skip, onCancelSetup: cancel, setupWorkspace: { worktreePath: "/repo/worktree", branch: "feature/test" } },
      { i18n: true },
    );
    await expandCollapsed();
    const cards = container.querySelectorAll("[data-setup-refusal]");
    expect(cards).toHaveLength(1);
    expect(cards[0]!.textContent).toContain("setup-child");
    expect(cards[0]!.textContent).toContain("/repo/worktree");
    expect(cards[0]!.textContent).toContain("feature/test");

    await act(async () => { [...cards[0]!.querySelectorAll("button")].find((b) => b.textContent === "Start without setup")!.click(); });
    expect(skip).toHaveBeenCalledExactlyOnceWith("prep");

    await act(async () => { [...cards[0]!.querySelectorAll("button")].find((b) => b.textContent === "Delete thread")!.click(); });
    expect(cancel).toHaveBeenCalledExactlyOnceWith("prep");

    await renderTimeline(client, { threadId: "setup-child", lines: childLines, onSkipSetup: null }, { i18n: true });
    expect(container.querySelector("[data-setup-refusal]")?.textContent).toContain("Open this thread on its host machine");
    expect([...container.querySelectorAll("button")].some((b) => b.textContent === "Start without setup")).toBe(false);
  });

  it("keeps a child's changed-file action on the child's original run", async () => {
    const changes = (threadId: string, fileName: string) => [
      ev(1, AT, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      ev(2, AT, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem(threadId, "r", "edit", AT, { type: "file_change", fileName, additions: 1, deletions: 0 }) }),
      ev(3, AT, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem(threadId, "r", "answer", AT, { type: "assistant_message", messageId: "answer", text: `${threadId} answer`, streaming: false }) }),
      ev(4, AT, { type: "run.finished", runId: "r", outcome: "completed" }),
    ];
    const childLines = changes("diff-child", "/repo/child.txt");
    const { client } = await openHost(
      (w) => ({
        "diff-parent": { card: makeCard("diff-parent"), lines: changes("diff-parent", "/repo/parent.txt") },
        "diff-child": { card: makeCard("diff-child", { forkedFrom: { threadId: "diff-parent", epoch: w.epoch, seq: 4, runId: "r" } }), lines: childLines },
      }),
      { watch: "diff-child" },
    );
    const openDiff = vi.fn();
    await renderTimeline(client, { threadId: "diff-child", lines: childLines, cwd: "/repo", onOpenTurnDiff: openDiff }, { i18n: true });
    expect(container.querySelector('[data-changed-files-state="collapsed"]')).not.toBeNull();
    expect(container.querySelector('[data-changed-file-row="child.txt"]')).toBeNull();
    await act(async () => { container.querySelector<HTMLButtonElement>("[data-changed-files-header] button")!.click(); });
    const changed = container.querySelector<HTMLElement>('[data-changed-file-row="child.txt"]');
    expect(changed).not.toBeNull();
    expect(container.querySelector('[data-changed-file-row="parent.txt"]')).toBeNull();
    await act(async () => { changed!.click(); });
    expect(openDiff).toHaveBeenCalledWith("r", "child.txt");
  });

  it("keeps colliding tool decorations attached to their own source", async () => {
    const rowsFor = (threadId: string, path: string) => [
      ev(1, AT, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      ev(2, AT, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem(threadId, "r", "call", AT, { type: "dynamic_tool", toolName: "mcp__goat__goat_run", input: { code: "return 1" }, outputMeta: { innerCalls: [{ path, status: "completed", summary: path }] } }) }),
      ev(3, AT, { type: "run.finished", runId: "r", outcome: "completed" }),
    ];
    const childLines = rowsFor("decor-child", "child.operation");
    const { client } = await openHost(
      (w) => ({
        "decor-parent": { card: makeCard("decor-parent"), lines: rowsFor("decor-parent", "parent.operation") },
        "decor-child": { card: makeCard("decor-child", { forkedFrom: { threadId: "decor-parent", epoch: w.epoch, seq: 3, runId: "r" } }), lines: childLines },
      }),
      { watch: "decor-child" },
    );
    await renderTimeline(client, { threadId: "decor-child", lines: childLines }, { i18n: true });
    await expandCollapsed();
    const toolRows = container.querySelectorAll<HTMLElement>('[data-v2-item-type="dynamic_tool"]');
    expect(toolRows).toHaveLength(2);
    await act(async () => { toolRows[0]!.click(); toolRows[1]!.click(); });
    expect(toolRows[0]!.textContent).toContain("parent.operation");
    expect(toolRows[0]!.textContent).not.toContain("child.operation");
    expect(toolRows[1]!.textContent).toContain("child.operation");
    expect(toolRows[1]!.textContent).not.toContain("parent.operation");
  });

  it("forks directly without opening a menu when the thread has no git repo or project", async () => {
    const lines = twoTurnLines("t-fork-direct");
    installPalettePort({ activeThreadId: "t-fork-direct" } as PaletteHostPort);
    const { client } = await openHost(() => ({
      "t-fork-direct": { card: makeCard("t-fork-direct", { projectId: null, workspace: null }), lines },
    }));
    const commandSpy = vi.spyOn(client, "command");
    const onOpenThread = vi.fn();

    await renderTimeline(client, { threadId: "t-fork-direct", lines, onOpenThread });
    const forkBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Fork from this response"]');
    expect(forkBtn).not.toBeNull();
    await act(async () => { forkBtn!.click(); });
    await vi.waitFor(() => expect(onOpenThread).toHaveBeenCalledTimes(1));

    expect(container.querySelector("[data-turn-fork-menu]")).toBeNull();
    expect(commandSpy).toHaveBeenCalledWith({ type: "fork_thread", threadId: "t-fork-direct", runId: "r-1" });
  });

  it("FakeHost resolves inherited lines by reference through the fork boundary", async () => {
    const lines = twoTurnLines("t-slice");
    const { world, fake, client } = await openHost(() => ({ "t-slice": { card: makeCard("t-slice"), lines } }));
    const res = await client.command({ type: "fork_thread", threadId: "t-slice", runId: "r-1" });
    expect(res.ok).toBe(true);
    const forkedId = res.value!.threadId!;
    const forkedThread = fake.world.threads[forkedId]!;
    expect(forkedThread).toBeDefined();
    expect(forkedThread.card.forkedFrom).toEqual({ threadId: "t-slice", epoch: world.epoch, seq: 4, runId: "r-1" });
    expect(forkedThread.lines.map((l) => l.type)).toEqual(["thread.created"]);

    const stop = client.watchThread(forkedId);
    onTestFinished(() => stop());
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[forkedId]?.caughtUp).toBe(true));
    const inherited = client.getSnapshot().state.threads[forkedId]!.inherited!;
    expect(inherited.segments).toHaveLength(1);
    expect(inherited.segments[0]!.lines).toEqual(lines.slice(0, 4));
    expect(inherited.segments[0]!.lines.some((l) => "runId" in l && l.runId === "r-2")).toBe(false);
  });
});
