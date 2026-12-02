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
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { toastManager } from "../../../components/ui/toast.tsx";
import { useRightPanelStore } from "../../../rightPanelStore.ts";
import { deriveRevertTurnCountByUserMessageId } from "../../../sessionRevert.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../../../session-logic.ts";
import {
  executeCheckpointRollback,
  resolveCheckpointItemRollbackTarget,
  useCheckpointRollbackStore,
} from "../../state/checkpointRollback.ts";
import { projectGoat2Thread } from "./projectThread.ts";
import { V1I18n } from "../i18n.tsx";
import { projectGoat2Lines } from "./projectThread.ts";
import {
  deriveTurnDiffSummaries,
  toTimelineTurnDiffSummaries,
} from "./turnDiffSummaries.ts";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";
import { V2ItemInspector } from "../../../components/chat/V2ItemInspector.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { TimelineProjectedItemsContext, TimelineThreadContext } from "./threadContext.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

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
    ...overrides,
  };
}

function threeTurnLines(threadId: string): LogLine[] {
  const t0 = "2026-12-01T00:00:00.000Z";
  const t1 = "2026-12-01T00:00:05.000Z";
  const t2 = "2026-12-01T00:00:10.000Z";
  const t3 = "2026-12-01T00:00:15.000Z";
  const t4 = "2026-12-01T00:00:20.000Z";
  const t5 = "2026-12-01T00:00:25.000Z";
  return [
    // Turn 1: no file edits (pure Q&A)
    makeLine(1, t0, { type: "input.accepted", inputId: "u-1", text: "Explain architecture", from: { kind: "user" }, mode: "steer" }),
    makeLine(2, t0, { type: "run.started", runId: "r-1", inputIds: ["u-1"], generation: 1, engineRef: null }),
    makeLine(3, t1, {
      type: "item.completed",
      runId: "r-1",
      engineLocator: null,
      item: makeItem(threadId, "r-1", "a-1", t1, {
        type: "assistant_message",
        messageId: "a-1",
        text: "Architecture overview.",
        streaming: false,
      }),
    }),
    makeLine(4, t1, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    // Turn 2: edits src/app.ts
    makeLine(5, t2, { type: "input.accepted", inputId: "u-2", text: "Refactor app.ts", from: { kind: "user" }, mode: "steer" }),
    makeLine(6, t2, { type: "run.started", runId: "r-2", inputIds: ["u-2"], generation: 1, engineRef: null }),
    makeLine(7, t2, {
      type: "item.completed",
      runId: "r-2",
      engineLocator: null,
      item: makeItem(threadId, "r-2", "fc-2", t2, {
        type: "file_change",
        fileName: "/repo/src/app.ts",
        additions: 10,
        deletions: 4,
      }),
    }),
    makeLine(8, t3, {
      type: "item.completed",
      runId: "r-2",
      engineLocator: null,
      item: makeItem(threadId, "r-2", "a-2", t3, {
        type: "assistant_message",
        messageId: "a-2",
        text: "Refactored app.ts.",
        streaming: false,
      }),
    }),
    makeLine(9, t3, { type: "run.finished", runId: "r-2", outcome: "completed" }),
    // Turn 3: edits src/util.ts
    makeLine(10, t4, { type: "input.accepted", inputId: "u-3", text: "Add helper", from: { kind: "user" }, mode: "steer" }),
    makeLine(11, t4, { type: "run.started", runId: "r-3", inputIds: ["u-3"], generation: 1, engineRef: null }),
    makeLine(12, t5, {
      type: "item.completed",
      runId: "r-3",
      engineLocator: null,
      item: makeItem(threadId, "r-3", "a-3", t5, {
        type: "assistant_message",
        messageId: "a-3",
        text: "Added helper.",
        streaming: false,
      }),
    }),
    makeLine(13, t5, { type: "run.finished", runId: "r-3", outcome: "completed" }),
  ];
}

describe("Checkpoint Rollback UI, Undo safety & FakeHost", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    useCheckpointRollbackStore.getState().resetForTests();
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
    useCheckpointRollbackStore.getState().resetForTests();
    vi.restoreAllMocks();
  });

  it("maps every user message to its exact prior checkpoint turn (0, 1, 2) even when Turn 1 had no file edits", () => {
    const lines = threeTurnLines("t-map");
    const projected = projectGoat2Lines("t-map", lines);
    const hostTurns = [
      { turn: 0, runId: null, status: "ready" as const, capturedAt: "2026-12-01T00:00:00.000Z", files: { count: 0, additions: 0, deletions: 0 } },
      { turn: 1, runId: "r-1", status: "ready" as const, capturedAt: "2026-12-01T00:00:05.000Z", files: { count: 0, additions: 0, deletions: 0 } },
      { turn: 2, runId: "r-2", status: "ready" as const, capturedAt: "2026-12-01T00:00:15.000Z", files: { count: 1, additions: 10, deletions: 4 } },
      { turn: 3, runId: "r-3", status: "ready" as const, capturedAt: "2026-12-01T00:00:25.000Z", files: { count: 0, additions: 0, deletions: 0 } },
    ];
    const summaries = deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs, "/repo", hostTurns);
    expect(summaries.map((s) => ({ runId: s.runId, turn: s.checkpointTurnCount, files: s.files.length }))).toEqual([
      { runId: "r-1", turn: 1, files: 0 },
      { runId: "r-2", turn: 2, files: 1 },
      { runId: "r-3", turn: 3, files: 0 },
    ]);

    const entries = deriveTimelineEntriesFromVisibleTurnItems({
      visibleTurnItems: projected.visibleTurnItems,
      optimisticMessages: [],
    });
    const map = deriveRevertTurnCountByUserMessageId({
      timelineEntries: entries,
      checkpoints: toTimelineTurnDiffSummaries(summaries),
      threadStartCheckpointAvailable: true,
    });
    expect(map.get("u-1" as never)).toBe(0);
    expect(map.get("u-2" as never)).toBe(1);
    expect(map.get("u-3" as never)).toBe(2);
  });

  it("opens CheckpointRollbackDialog from Edit from here, supports Inspect diff, Copy only, Restore files & edit, and Undo", async () => {
    const world = demoWorld();
    const lines = threeTurnLines("t-rb-ui");
    const card = makeCard("t-rb-ui");
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "vcsDiff").mockResolvedValue({
      scope: "turn",
      state: "ready",
      files: [],
      totals: { count: 0, additions: 0, deletions: 0 },
      turns: [
        { turn: 0, runId: null, status: "ready", capturedAt: "2026-12-01T00:00:00.000Z", files: { count: 0, additions: 0, deletions: 0 } },
        { turn: 1, runId: "r-1", status: "ready", capturedAt: "2026-12-01T00:00:05.000Z", files: { count: 0, additions: 0, deletions: 0 } },
        { turn: 2, runId: "r-2", status: "ready", capturedAt: "2026-12-01T00:00:15.000Z", files: { count: 1, additions: 10, deletions: 4 } },
        { turn: 3, runId: "r-3", status: "ready", capturedAt: "2026-12-01T00:00:25.000Z", files: { count: 0, additions: 0, deletions: 0 } },
      ],
    });
    const commandSpy = vi.spyOn(client, "command");
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-rb");
    const onSetComposerDraft = vi.fn();
    const onOpenTurnDiff = vi.fn();

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: card.id,
              lines,
              streaming: {},
              cwd: "/repo",
              onOpenThread: vi.fn(),
              onOpenTurnDiff,
              onSetComposerDraft,
            }),
          }),
        }),
      );
      await new Promise((r) => setTimeout(r, 30));
    });

    const editButtons = container.querySelectorAll<HTMLButtonElement>('button[aria-label="Edit from here"]');
    expect(editButtons.length).toBe(3);

    // Click Edit from here on user message 3 (rolls back to Turn 2)
    await act(async () => {
      editButtons[2]!.click();
    });

    const dialog = document.querySelector('[data-checkpoint-rollback-dialog]');
    expect(dialog).not.toBeNull();
    expect(dialog?.textContent).toContain("Roll back workspace to Turn 2");
    expect(dialog?.textContent).toContain("safety snapshot");

    // Inspect diff opens Changes panel on Turn 2
    const inspectBtn = document.querySelector<HTMLButtonElement>('[data-checkpoint-inspect-diff]');
    expect(inspectBtn).not.toBeNull();
    await act(async () => {
      inspectBtn!.click();
    });
    expect(onOpenTurnDiff).toHaveBeenCalledWith("r-2", undefined);
    expect(document.querySelector('[data-checkpoint-rollback-dialog]')).toBeNull();

    // Re-open and test "Copy to composer only" (no revert_checkpoint RPC)
    await act(async () => {
      editButtons[2]!.click();
    });
    const copyOnlyBtn = document.querySelector<HTMLButtonElement>('[data-checkpoint-copy-only]');
    expect(copyOnlyBtn).not.toBeNull();
    await act(async () => {
      copyOnlyBtn!.click();
    });
    expect(onSetComposerDraft).toHaveBeenCalledWith("Add helper");
    expect(commandSpy).not.toHaveBeenCalledWith(expect.objectContaining({ type: "revert_checkpoint" }));

    // Re-open and test "Restore files & edit"
    await act(async () => {
      editButtons[2]!.click();
    });
    const confirmBtn = document.querySelector<HTMLButtonElement>('[data-checkpoint-confirm-restore]');
    expect(confirmBtn).not.toBeNull();
    expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id] ?? 0).toBe(0);

    await act(async () => {
      confirmBtn!.click();
      await new Promise((r) => setTimeout(r, 20));
    });

    expect(commandSpy).toHaveBeenCalledWith({
      type: "revert_checkpoint",
      threadId: "t-rb-ui",
      turn: 2,
      restoreFiles: true,
    });
    expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id]).toBe(1);
    expect(onSetComposerDraft).toHaveBeenCalledTimes(2);
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "success",
        title: "Workspace restored to Turn 2",
      }),
    );

    // Inline Undo banner appears and triggers undo: true (omitting turn!)
    const undoBtn = container.querySelector<HTMLButtonElement>('[data-checkpoint-undo-action]');
    expect(undoBtn).not.toBeNull();
    await act(async () => {
      undoBtn!.click();
      await new Promise((r) => setTimeout(r, 20));
    });

    const undoCall = commandSpy.mock.calls
      .map((c) => c[0])
      .find((body) => body.type === "revert_checkpoint" && "undo" in body && body.undo === true);
    expect(undoCall).toEqual({
      type: "revert_checkpoint",
      threadId: "t-rb-ui",
      restoreFiles: true,
      undo: true,
    });
    expect("turn" in (undoCall ?? {})).toBe(false);
    expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id]).toBe(2);
    expect(container.querySelector('[data-checkpoint-undo-banner]')).toBeNull();
    // Silence unused import lint
    expect(useRightPanelStore).toBeDefined();
  });

  it("refuses checkpoint rollback cleanly while a turn is active and FakeHost enforces active-turn / arg guards", async () => {
    const world = demoWorld();
    const t0 = "2026-12-01T00:00:00.000Z";
    const activeLines: LogLine[] = [
      makeLine(1, t0, { type: "input.accepted", inputId: "u-1", text: "Working", from: { kind: "user" }, mode: "steer" }),
      makeLine(2, t0, { type: "run.started", runId: "r-active", inputIds: ["u-1"], generation: 1, engineRef: null }),
    ];
    const card = makeCard("t-active-rb");
    world.threads[card.id] = { card, lines: activeLines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-warn");
    await new Promise((r) => setTimeout(r, 20));

    // Client-side active-turn guard blocks before RPC
    const blocked = await executeCheckpointRollback({
      client,
      threadId: card.id,
      turn: 0,
      restoreFiles: true,
      isWorking: true,
    });
    expect(blocked.ok).toBe(false);
    expect(blocked.errorMessage).toContain("Stop the current turn");
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "warning",
        description: "Stop the current turn before rolling back.",
      }),
    );

    // FakeHost also refuses active turn directly
    const hostRefusal = await client.command({
      type: "revert_checkpoint",
      threadId: card.id,
      turn: 0,
      restoreFiles: true,
    });
    expect(hostRefusal.ok).toBe(false);
    expect(hostRefusal.error?.reason).toBe("not_allowed");

    // Finish the run and test FakeHost invalid-arg + success + undo cycle
    fake.world.threads[card.id]!.lines.push(
      makeLine(3, t0, { type: "run.finished", runId: "r-active", outcome: "completed" }),
    );
    const badArgs = await client.command({
      type: "revert_checkpoint",
      threadId: card.id,
      turn: 0,
      restoreFiles: true,
      undo: true,
    });
    expect(badArgs.ok).toBe(false);
    expect(badArgs.error?.reason).toBe("invalid_request");

    const okRevert = await client.command({
      type: "revert_checkpoint",
      threadId: card.id,
      turn: 0,
      restoreFiles: true,
    });
    expect(okRevert.ok).toBe(true);
    expect(okRevert.value?.checkpointRevert).toEqual({
      threadId: card.id,
      revertedToTurn: 0,
      restoredFiles: true,
      restoredCommit: "ckpt-turn-0",
      undoAvailable: true,
    });

    const okUndo = await client.command({
      type: "revert_checkpoint",
      threadId: card.id,
      restoreFiles: true,
      undo: true,
    });
    expect(okUndo.ok).toBe(true);
    expect(okUndo.value?.checkpointRevert).toEqual({
      threadId: card.id,
      restoredFiles: true,
      restoredCommit: "undo-from-turn-0",
      undoAvailable: false,
    });
  });

  it("expires the Undo banner permanently after a newer turn starts and completes (R1 P1-1)", async () => {
    const world = demoWorld();
    const t0 = "2026-12-01T10:00:00.000Z";
    const card: ThreadCard = {
      ...makeCard("t-rb-expire"),
      lastRun: { runId: "r-1", outcome: "completed", finishedAt: t0 },
    };
    const initialLines: LogLine[] = [
      makeLine(1, t0, { type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null }),
      makeLine(2, t0, { type: "input.accepted", inputId: "in-1", text: "First prompt", mode: "followup", from: { kind: "user" } }),
      makeLine(3, t0, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: makeItem("t-rb-expire", "r-1", "it-a1", t0, { type: "assistant_message", messageId: "m-a1", text: "Done 1" }),
      }),
      makeLine(4, t0, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    ];
    world.threads[card.id] = { card, lines: [...initialLines] };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(toastManager, "add").mockReturnValue("toast-expire");

    // Wait for initial cards snapshot to arrive.
    await new Promise((r) => setTimeout(r, 30));

    // Perform rollback -> Undo banner appears while still on r-1.
    const reverted = await executeCheckpointRollback({
      client,
      threadId: card.id,
      turn: 0,
      restoreFiles: true,
      completedRunCount: 1,
    });
    expect(reverted.ok).toBe(true);

    const renderTimeline = (lines: LogLine[]) => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: card.id,
              cwd: "/repo",
              lines,
              streaming: {},
              onOpenThread: vi.fn(),
            }),
          }),
        }),
      );
    };

    await act(async () => {
      renderTimeline(initialLines);
      await new Promise((r) => setTimeout(r, 30));
    });
    expect(container.querySelector("[data-checkpoint-undo-banner]")).not.toBeNull();

    // A new turn starts and completes -> Undo banner must remain hidden/expired forever.
    const t1 = "2026-12-01T10:05:00.000Z";
    const afterNewTurn: LogLine[] = [
      ...initialLines,
      makeLine(5, t1, { type: "run.started", runId: "r-2", inputIds: ["in-2"], generation: 1, engineRef: null }),
      makeLine(6, t1, { type: "input.accepted", inputId: "in-2", text: "New edit", mode: "followup", from: { kind: "user" } }),
      makeLine(7, t1, {
        type: "item.completed",
        runId: "r-2",
        engineLocator: null,
        item: makeItem("t-rb-expire", "r-2", "it-a2", t1, { type: "assistant_message", messageId: "m-a2", text: "Done 2" }),
      }),
      makeLine(8, t1, { type: "run.finished", runId: "r-2", outcome: "completed" }),
    ];

    await act(async () => {
      renderTimeline(afterNewTurn);
      await new Promise((r) => setTimeout(r, 30));
    });
    expect(container.querySelector("[data-checkpoint-undo-banner]")).toBeNull();
  });

  it("rolls back to Turn 0 (thread start) via HostClient.revertCheckpoint and surfaces host refusals without mutating state", async () => {
    const world = demoWorld();
    const lines = threeTurnLines("t-rb-t0");
    const card = makeCard("t-rb-t0");
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "vcsDiff").mockResolvedValue({
      scope: "turn",
      state: "ready",
      files: [],
      totals: { count: 0, additions: 0, deletions: 0 },
      turns: [
        { turn: 0, runId: null, status: "ready", capturedAt: "2026-12-01T00:00:00.000Z", files: { count: 0, additions: 0, deletions: 0 } },
        { turn: 1, runId: "r-1", status: "ready", capturedAt: "2026-12-01T00:00:05.000Z", files: { count: 0, additions: 0, deletions: 0 } },
        { turn: 2, runId: "r-2", status: "ready", capturedAt: "2026-12-01T00:00:15.000Z", files: { count: 1, additions: 10, deletions: 4 } },
        { turn: 3, runId: "r-3", status: "ready", capturedAt: "2026-12-01T00:00:25.000Z", files: { count: 0, additions: 0, deletions: 0 } },
      ],
    });
    const revertSpy = vi.spyOn(client, "revertCheckpoint");
    const commandSpy = vi.spyOn(client, "command");
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-t0");
    const onSetComposerDraft = vi.fn();

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: card.id,
              lines,
              streaming: {},
              cwd: "/repo",
              onOpenThread: vi.fn(),
              onSetComposerDraft,
            }),
          }),
        }),
      );
      await new Promise((r) => setTimeout(r, 30));
    });

    // Click Edit from here on user message 1 (rolls back to Turn 0 = thread start).
    const editButtons = container.querySelectorAll<HTMLButtonElement>('button[aria-label="Edit from here"]');
    expect(editButtons.length).toBe(3);
    await act(async () => {
      editButtons[0]!.click();
    });

    const dialog = document.querySelector("[data-checkpoint-rollback-dialog]");
    expect(dialog).not.toBeNull();
    expect(dialog?.textContent).toContain("Roll back workspace to thread start");

    // 1. Simulate host refusal (e.g. non-git workspace): dialog stays open, error toast fires, diffEpoch stays 0.
    commandSpy.mockResolvedValueOnce({
      type: "command_result",
      reqId: "refused-1",
      ok: false,
      error: {
        code: "unavailable",
        reason: "not_available",
        message: "This thread's folder is not a git repository.",
        retryable: false,
      },
    });
    const confirmBtn = document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]");
    expect(confirmBtn).not.toBeNull();
    await act(async () => {
      confirmBtn!.click();
      await new Promise((r) => setTimeout(r, 20));
    });

    expect(revertSpy).toHaveBeenCalledWith({
      threadId: "t-rb-t0",
      turn: 0,
      restoreFiles: true,
    });
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "error",
        title: "Could not roll back checkpoint",
        description: "This thread's folder is not a git repository.",
      }),
    );
    expect(document.querySelector("[data-checkpoint-rollback-dialog]")).not.toBeNull();
    expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id] ?? 0).toBe(0);
    expect(container.querySelector("[data-checkpoint-undo-banner]")).toBeNull();
    expect(onSetComposerDraft).not.toHaveBeenCalled();

    // 2. Retry succeeds against FakeHost: sends real revert_checkpoint for turn 0, bumps diffEpoch, sets composer, shows Undo.
    await act(async () => {
      document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]")!.click();
      await new Promise((r) => setTimeout(r, 20));
    });

    expect(commandSpy).toHaveBeenLastCalledWith({
      type: "revert_checkpoint",
      threadId: "t-rb-t0",
      turn: 0,
      restoreFiles: true,
    });
    expect(document.querySelector("[data-checkpoint-rollback-dialog]")).toBeNull();
    expect(onSetComposerDraft).toHaveBeenCalledWith("Explain architecture");
    expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id]).toBe(1);
    const undoBanner = container.querySelector("[data-checkpoint-undo-banner]");
    expect(undoBanner?.textContent).toContain("Workspace restored to thread start.");

    // 3. Invalid invocation without turn (and undo !== true) is rejected before hitting the wire.
    const beforeCount = commandSpy.mock.calls.length;
    const invalidOutcome = await executeCheckpointRollback({
      client,
      threadId: card.id,
      restoreFiles: true,
    });
    expect(invalidOutcome.ok).toBe(false);
    expect(commandSpy.mock.calls.length).toBe(beforeCount);
  });

  it("refuses checkpoint rollback without guessing item.ordinal when runId is absent from host checkpoints and turn diffs (F1)", async () => {
    const world = demoWorld();
    const t0 = "2026-12-01T12:00:00.000Z";
    const card = makeCard("t-rb-unmapped");
    // Checkpoint item belongs to a late runId ("r-unmapped") whose TurnItem.ordinal is 0,
    // and neither hostCheckpoints nor turnDiffSummaries map that runId to a host turn number.
    const lines: LogLine[] = [
      makeLine(1, t0, {
        type: "item.completed",
        runId: "r-unmapped",
        engineLocator: null,
        item: makeItem("t-rb-unmapped", "r-unmapped", "ckpt-unmapped-1", t0, {
          type: "checkpoint",
          checkpointId: "ckpt-unmapped",
          scopeId: "scope-unmapped",
          status: "completed",
          files: [{ path: "src/app.ts", kind: "modified", additions: 2, deletions: 1 }],
        }),
      }),
    ];
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const commandSpy = vi.spyOn(client, "command");
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-unmapped");

    const projected = projectGoat2Thread({ threadId: card.id, lines, streaming: {} });
    const unresolved = resolveCheckpointItemRollbackTarget({
      checkpointId: "ckpt-unmapped",
      visibleTurnItems: projected.visibleTurnItems,
      hostCheckpoints: [{ runId: "r-other", turn: 3 }],
      turnDiffSummaries: [{ runId: "r-other", checkpointTurnCount: 3 }],
    });
    // Must stay null rather than falling back to TurnItem.ordinal (0).
    expect(unresolved.turn).toBeNull();
    expect(unresolved.runId).toBe("r-unmapped");
    expect(unresolved.filesSummary).toEqual({ count: 1, additions: 2, deletions: 1 });

    // Authoritative host checkpoint mapping still resolves the exact host turn.
    const resolved = resolveCheckpointItemRollbackTarget({
      checkpointId: "ckpt-unmapped",
      visibleTurnItems: projected.visibleTurnItems,
      hostCheckpoints: [{ runId: "r-unmapped", turn: 4 }],
      turnDiffSummaries: [],
    });
    expect(resolved.turn).toBe(4);

    // Passing unresolved turn to executeCheckpointRollback refuses safely without sending revert_checkpoint.
    const refused = await executeCheckpointRollback({
      client,
      threadId: card.id,
      ...(unresolved.turn !== null ? { turn: unresolved.turn } : {}),
      restoreFiles: true,
    });
    expect(refused.ok).toBe(false);
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "error",
        title: "Could not roll back checkpoint",
        description: "The target turn for this checkpoint could not be identified.",
      }),
    );
    expect(commandSpy).not.toHaveBeenCalledWith(
      expect.objectContaining({ type: "revert_checkpoint" }),
    );
  });

  it("never resolves a >10-turn tail window Turn 41 to Turn 1 before vcsDiff loads, and resolves strictly to Turn 41 once loaded", async () => {
    const world = demoWorld();
    const card = makeCard("t-tail-rb");
    const lines: LogLine[] = [];
    let seq = 1;
    for (let turn = 41; turn <= 52; turn += 1) {
      const runId = `r-${turn}`;
      const ts = `2026-12-01T00:${String(turn - 41).padStart(2, "0")}:00.000Z`;
      lines.push(
        makeLine(seq++, ts, {
          type: "input.accepted",
          inputId: `u-${turn}`,
          text: `Prompt ${turn}`,
          from: { kind: "user" },
          mode: "steer",
        }),
        makeLine(seq++, ts, { type: "run.started", runId, inputIds: [`u-${turn}`], generation: 1, engineRef: null }),
        makeLine(seq++, ts, {
          type: "item.completed",
          runId,
          engineLocator: null,
          item: makeItem(card.id, runId, `a-${turn}`, ts, {
            type: "assistant_message",
            messageId: `a-${turn}`,
            text: `Reply ${turn}`,
            streaming: false,
          }),
        }),
        makeLine(seq++, ts, { type: "run.finished", runId, outcome: "completed" }),
      );
    }
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    let resolveVcsDiff: ((value: Awaited<ReturnType<HostClient["vcsDiff"]>>) => void) | null = null;
    vi.spyOn(client, "vcsDiff").mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveVcsDiff = resolve;
        }),
    );

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: card.id,
              lines,
              streaming: {},
              cwd: "/repo",
              history: { hasOlder: true, loading: false, onLoadOlder: vi.fn() },
              onOpenThread: vi.fn(),
            }),
          }),
        }),
      );
      await new Promise((r) => setTimeout(r, 30));
    });

    // Before vcsDiff resolves: ZERO "Edit from here" buttons (cannot falsely map Turn 41 -> Turn 1 or Turn 0).
    expect(container.querySelectorAll('button[aria-label="Edit from here"]').length).toBe(0);

    // Resolve vcsDiff with real host turns 0 and 41..52.
    await act(async () => {
      resolveVcsDiff?.({
        scope: "turn",
        state: "ready",
        files: [],
        totals: { count: 0, additions: 0, deletions: 0 },
        turns: [
          { turn: 0, runId: null, status: "ready", capturedAt: "2026-12-01T00:00:00.000Z", files: { count: 0, additions: 0, deletions: 0 } },
          ...Array.from({ length: 12 }, (_, idx) => ({
            turn: 41 + idx,
            runId: `r-${41 + idx}`,
            status: "ready" as const,
            capturedAt: `2026-12-01T00:${String(idx).padStart(2, "0")}:05.000Z`,
            files: { count: 0, additions: 0, deletions: 0 },
          })),
        ],
      });
      await new Promise((r) => setTimeout(r, 30));
    });

    // First visible turn (u-41) predates visible predecessor (Turn 40 is off-window), so only u-42..u-52 (11 buttons) map,
    // and the first button (u-42) targets Turn 41 — NEVER Turn 1 or Turn 0.
    const editButtons = container.querySelectorAll<HTMLButtonElement>('button[aria-label="Edit from here"]');
    expect(editButtons.length).toBe(11);
    await act(async () => {
      editButtons[0]!.click();
    });
    const dialog = document.querySelector("[data-checkpoint-rollback-dialog]");
    expect(dialog?.textContent).toContain("Roll back workspace to Turn 41");
    expect(dialog?.textContent).not.toContain("Turn 1");
    expect(dialog?.textContent).not.toContain("thread start");
  });

  it("hides checkpoint Roll back and Edit from here on non-git workspaces, offers Copy to composer, and never triggers rollback", async () => {
    const world = demoWorld();
    const card = makeCard("t-nongit");
    const t0 = "2026-12-01T00:00:00.000Z";
    const lines: LogLine[] = [
      ...threeTurnLines(card.id),
      makeLine(14, t0, {
        type: "item.completed",
        runId: "r-2",
        engineLocator: null,
        item: makeItem(card.id, "r-2", "ckpt-nongit-1", t0, {
          type: "checkpoint",
          checkpointId: "ckpt-nongit",
          scopeId: "scope-nongit",
          status: "completed",
          files: [{ path: "src/app.ts", kind: "modified", additions: 1, deletions: 0 }],
        }),
      }),
    ];
    world.threads[card.id] = { card, lines };
    // FakeHost returns state: "not_repository" for vcs_diff by default (non-git workspace).
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const commandSpy = vi.spyOn(client, "command");
    const onSetComposerDraft = vi.fn();

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: card.id,
              lines,
              streaming: {},
              cwd: "/not-a-git-repo",
              onOpenThread: vi.fn(),
              onSetComposerDraft,
            }),
          }),
        }),
      );
      await new Promise((r) => setTimeout(r, 30));
    });

    // Non-git workspace must hide "Edit from here" and show "Copy to composer" instead.
    expect(container.querySelectorAll('button[aria-label="Edit from here"]').length).toBe(0);
    const copyButtons = container.querySelectorAll<HTMLButtonElement>('button[aria-label="Copy to composer"]');
    expect(copyButtons.length).toBe(3);

    await act(async () => {
      copyButtons[0]!.click();
    });
    expect(onSetComposerDraft).toHaveBeenCalledWith("Explain architecture");
    expect(commandSpy).not.toHaveBeenCalledWith(expect.objectContaining({ type: "revert_checkpoint" }));

    // Checkpoint inspector must NOT render an active "Roll back" button on a non-git workspace.
    const projected = projectGoat2Lines(card.id, lines);
    const ckptItem = projected.visibleTurnItems.find((p) => p.item.type === "checkpoint");
    expect(ckptItem).toBeDefined();
    const map = new Map([[ckptItem!.sourceItemId, ckptItem!]]);
    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(TimelineThreadContext.Provider, {
            value: card.id,
            children: createElement(TimelineProjectedItemsContext.Provider, {
              value: map,
              children: createElement(V2ItemInspector, {
                environmentId: GOAT2_ENVIRONMENT_ID,
                projectedItem: ckptItem!,
                onOpenThread: vi.fn(),
                onRollbackCheckpoint: vi.fn(),
                onImageExpand: vi.fn(),
              }),
            }),
          }),
        }),
      );
    });
    const rollbackBtn = [...container.querySelectorAll("button")].find((b) =>
      b.textContent?.includes("Roll back"),
    );
    expect(rollbackBtn).toBeUndefined();
  });

  it("hides active Roll back on unresolved checkpoints missing valid host turn metadata", async () => {
    const world = demoWorld();
    const card = makeCard("t-unresolved-ckpt");
    const t0 = "2026-12-01T00:00:00.000Z";
    const lines: LogLine[] = [
      makeLine(1, t0, {
        type: "item.completed",
        runId: "r-unmapped",
        engineLocator: null,
        item: makeItem(card.id, "r-unmapped", "ckpt-unmapped-item", t0, {
          type: "checkpoint",
          checkpointId: "ckpt-unmapped",
          scopeId: "scope-1",
          status: "completed",
          files: [{ path: "src/app.ts", kind: "modified", additions: 1, deletions: 0 }],
        }),
      }),
    ];
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    // Even on a git repo with other valid turns, r-unmapped has no host checkpoint record.
    useCheckpointRollbackStore.getState().setThreadCheckpoints(card.id, {
      isGitRepo: true,
      turns: [{ turn: 1, runId: "r-other", status: "ready", capturedAt: t0, files: { count: 0, additions: 0, deletions: 0 } }],
    });
    const projected = projectGoat2Lines(card.id, lines);
    const ckptItem = projected.visibleTurnItems.find((p) => p.item.type === "checkpoint");
    expect(ckptItem).toBeDefined();
    const map = new Map([[ckptItem!.sourceItemId, ckptItem!]]);
    const onRollbackCheckpoint = vi.fn();

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(TimelineThreadContext.Provider, {
            value: card.id,
            children: createElement(TimelineProjectedItemsContext.Provider, {
              value: map,
              children: createElement(V2ItemInspector, {
                environmentId: GOAT2_ENVIRONMENT_ID,
                projectedItem: ckptItem!,
                onOpenThread: vi.fn(),
                onRollbackCheckpoint,
                onImageExpand: vi.fn(),
              }),
            }),
          }),
        }),
      );
      await new Promise((r) => setTimeout(r, 20));
    });

    const rollbackBtn = [...container.querySelectorAll("button")].find((b) =>
      b.textContent?.includes("Roll back"),
    );
    expect(rollbackBtn).toBeUndefined();
    expect(onRollbackCheckpoint).not.toHaveBeenCalled();
  });

  it("surfaces vcsDiff load errors instead of silently swallowing them", async () => {
    const world = demoWorld();
    const card = makeCard("t-vcs-err");
    const lines = threeTurnLines(card.id);
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    // Only the thread-level checkpoint load fails; the per-run changed-files read (scope turn + runId) mounts
    // deeper and may run first, so it must not consume the rejection meant for the thread load.
    const realVcsDiff = client.vcsDiff.bind(client);
    vi.spyOn(client, "vcsDiff").mockImplementation((input) =>
      input.runId === undefined ? Promise.reject(new Error("git checkpoint index unreadable")) : realVcsDiff(input),
    );

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: card.id,
              lines,
              streaming: {},
              cwd: "/repo",
              onOpenThread: vi.fn(),
            }),
          }),
        }),
      );
      await new Promise((r) => setTimeout(r, 30));
    });

    const errorBanner = container.querySelector('[data-checkpoint-load-error]');
    expect(errorBanner).not.toBeNull();
    expect(errorBanner?.getAttribute("role")).toBe("alert");
    expect(errorBanner?.textContent).toContain("git checkpoint index unreadable");
    expect(container.querySelectorAll('button[aria-label="Edit from here"]').length).toBe(0);
  });
});
