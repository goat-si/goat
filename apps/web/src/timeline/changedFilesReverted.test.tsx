// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";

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

import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { LogLine } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { toastManager } from "../components/ui/toast.tsx";
import {
  applyRevertedCheckpoint,
  executeCheckpointRollback,
  isTurnSummaryReverted,
  useCheckpointRollbackStore,
} from "../state/checkpointRollback.ts";
import { V1I18n } from "../i18n.tsx";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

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
  } as unknown as ThreadCard;
}

describe("ChangedFilesCard reverted wiring through TimelineAssistantRows (Verdict #90)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    useCheckpointRollbackStore.getState().resetForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    setWebLocaleForTest(null);
    act(() => root.unmount());
    container.remove();
    useCheckpointRollbackStore.getState().resetForTests();
    vi.restoreAllMocks();
  });

  it("marks reverted turn cards in EN and KO across rollback, dismiss, undo, and subsequent turns", async () => {
    const world = demoWorld();
    const t0 = "2026-12-01T10:00:00.000Z";
    const t1 = "2026-12-01T10:02:00.000Z";
    const card: ThreadCard = {
      ...makeCard("t-rb-cards"),
      lastRun: { runId: "r-2", outcome: "completed", finishedAt: t1 },
    } as unknown as ThreadCard;
    const twoTurns: LogLine[] = [
      makeLine(1, t0, { type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null }),
      makeLine(2, t0, { type: "input.accepted", inputId: "in-1", text: "Edit first file", mode: "followup", from: { kind: "user" } } as unknown as Parameters<typeof makeLine>[2]),
      makeLine(3, t0, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: makeItem("t-rb-cards", "r-1", "fc-1", t0, { type: "file_change", fileName: "src/first.ts", additions: 3, deletions: 1 }),
      }),
      makeLine(4, t0, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: makeItem("t-rb-cards", "r-1", "am-1", t0, { type: "assistant_message", messageId: "m-a1", text: "Updated first file.", streaming: false }),
      }),
      makeLine(5, t0, { type: "run.finished", runId: "r-1", outcome: "completed" }),
      makeLine(6, t1, { type: "run.started", runId: "r-2", inputIds: ["in-2"], generation: 1, engineRef: null }),
      makeLine(7, t1, { type: "input.accepted", inputId: "in-2", text: "Edit second file", mode: "followup", from: { kind: "user" } } as unknown as Parameters<typeof makeLine>[2]),
      makeLine(8, t1, {
        type: "item.completed",
        runId: "r-2",
        engineLocator: null,
        item: makeItem("t-rb-cards", "r-2", "fc-2", t1, { type: "file_change", fileName: "src/second.ts", additions: 5, deletions: 2 }),
      }),
      makeLine(9, t1, {
        type: "item.completed",
        runId: "r-2",
        engineLocator: null,
        item: makeItem("t-rb-cards", "r-2", "am-2", t1, { type: "assistant_message", messageId: "m-a2", text: "Updated second file.", streaming: false }),
      }),
      makeLine(10, t1, { type: "run.finished", runId: "r-2", outcome: "completed" }),
    ];
    world.threads[card.id] = { card, lines: [...twoTurns] };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    let hostTurns = [
      { turn: 0, runId: null, status: "ready", capturedAt: t0, files: { count: 0, additions: 0, deletions: 0 } },
      { turn: 1, runId: "r-1", status: "ready", capturedAt: t0, files: { count: 1, additions: 3, deletions: 1 } },
      { turn: 2, runId: "r-2", status: "ready", capturedAt: t1, files: { count: 1, additions: 5, deletions: 2 } },
    ];
    vi.spyOn(client, "vcsDiff").mockImplementation(async (input) => ({
      scope: "turn",
      state: "ready",
      ...(input.runId ? { runId: input.runId } : {}),
      files:
        input.runId === "r-1"
          ? [{ path: "src/first.ts", previousPath: null, changeType: "change", additions: 3, deletions: 1 }]
          : input.runId === "r-2"
            ? [{ path: "src/second.ts", previousPath: null, changeType: "change", additions: 5, deletions: 2 }]
            : input.runId === "r-3"
              ? [{ path: "src/third.ts", previousPath: null, changeType: "change", additions: 2, deletions: 0 }]
              : [],
      totals:
        input.runId === "r-1"
          ? { count: 1, additions: 3, deletions: 1 }
          : input.runId === "r-2"
            ? { count: 1, additions: 5, deletions: 2 }
            : input.runId === "r-3"
              ? { count: 1, additions: 2, deletions: 0 }
              : { count: 0, additions: 0, deletions: 0 },
      turns: hostTurns,
    }));
    vi.spyOn(toastManager, "add").mockReturnValue("toast-reverted-cards");

    await new Promise((r) => setTimeout(r, 30));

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
        } as Parameters<typeof HostProvider>[0]),
      );
    };

    await act(async () => {
      renderTimeline(twoTurns);
      await new Promise((r) => setTimeout(r, 40));
    });
    expect(container.querySelector('[data-changed-files-card="r-1"]')?.textContent).toContain("1 file changed");
    expect(container.querySelector('[data-changed-files-card="r-1"]')?.textContent).not.toContain("Reverted");
    expect(container.querySelector('[data-changed-files-card="r-2"]')?.textContent).toContain("1 file changed");
    expect(container.querySelector('[data-changed-files-card="r-2"]')?.textContent).not.toContain("Reverted");

    // Conversation-only rollback (restoreFiles: false) does NOT mark changed files as reverted.
    await act(async () => {
      const noRestore = await executeCheckpointRollback({
        client,
        threadId: card.id,
        turn: 1,
        restoreFiles: false,
        completedRunCount: 2,
      });
      expect(noRestore.ok).toBe(true);
    });
    expect(container.querySelector('[data-changed-files-card="r-2"]')?.textContent).not.toContain("Reverted");

    // Revert files to turn 1 -> turn 2 card shows Reverted, turn 1 stays active.
    await act(async () => {
      const res = await executeCheckpointRollback({
        client,
        threadId: card.id,
        turn: 1,
        restoreFiles: true,
        completedRunCount: 2,
      });
      expect(res.ok).toBe(true);
      await new Promise((r) => setTimeout(r, 30));
    });
    expect(container.querySelector('[data-changed-files-card="r-1"]')?.textContent).not.toContain("Reverted");
    expect(container.querySelector('[data-changed-files-card="r-2"]')?.textContent).toContain("1 file changed · Reverted");
    expect(container.querySelector('[data-changed-files-card="r-2"]')?.getAttribute("data-changed-files-reverted")).toBe("true");

    // Verify KO translation through webT.
    act(() => {
      setWebLocaleForTest("ko");
      renderTimeline(twoTurns);
    });
    expect(container.querySelector('[data-changed-files-card="r-2"]')?.textContent).toContain("파일 1개 변경됨 · 되돌림");
    act(() => {
      setWebLocaleForTest("en");
      renderTimeline(twoTurns);
    });

    // Dismissing the Undo strip does NOT clear the reverted marker.
    act(() => {
      useCheckpointRollbackStore.getState().clearUndoAvailable(card.id, { dismissed: true });
    });
    expect(container.querySelector('[data-changed-files-card="r-2"]')?.textContent).toContain("1 file changed · Reverted");

    // Undo restores pre-revert files and clears Reverted on turn 2.
    await act(async () => {
      const undoRes = await executeCheckpointRollback({
        client,
        threadId: card.id,
        restoreFiles: true,
        undo: true,
      });
      expect(undoRes.ok).toBe(true);
      await new Promise((r) => setTimeout(r, 30));
    });
    expect(container.querySelector('[data-changed-files-card="r-2"]')?.textContent).not.toContain("Reverted");
    expect(container.querySelector('[data-changed-files-card="r-2"]')?.getAttribute("data-changed-files-reverted")).toBeNull();

    // Revert to turn 1 again, then complete turn 3 -> turn 2 stays Reverted, turn 3 is active.
    await act(async () => {
      const res = await executeCheckpointRollback({
        client,
        threadId: card.id,
        turn: 1,
        restoreFiles: true,
        completedRunCount: 2,
      });
      expect(res.ok).toBe(true);
    });
    const t2 = "2026-12-01T10:04:00.000Z";
    hostTurns = [
      ...hostTurns,
      { turn: 3, runId: "r-3", status: "ready", capturedAt: t2, files: { count: 1, additions: 2, deletions: 0 } },
    ];
    const threeTurns: LogLine[] = [
      ...twoTurns,
      makeLine(11, t2, { type: "run.started", runId: "r-3", inputIds: ["in-3"], generation: 1, engineRef: null }),
      makeLine(12, t2, { type: "input.accepted", inputId: "in-3", text: "New edit", mode: "followup", from: { kind: "user" } } as unknown as Parameters<typeof makeLine>[2]),
      makeLine(13, t2, {
        type: "item.completed",
        runId: "r-3",
        engineLocator: null,
        item: makeItem("t-rb-cards", "r-3", "fc-3", t2, { type: "file_change", fileName: "src/third.ts", additions: 2, deletions: 0 }),
      }),
      makeLine(14, t2, {
        type: "item.completed",
        runId: "r-3",
        engineLocator: null,
        item: makeItem("t-rb-cards", "r-3", "am-3", t2, { type: "assistant_message", messageId: "m-a3", text: "Updated third file.", streaming: false }),
      }),
      makeLine(15, t2, { type: "run.finished", runId: "r-3", outcome: "completed" }),
    ];
    await act(async () => {
      renderTimeline(threeTurns);
      await new Promise((r) => setTimeout(r, 40));
    });
    expect(container.querySelector('[data-changed-files-card="r-1"]')?.textContent).not.toContain("Reverted");
    expect(container.querySelector('[data-changed-files-card="r-2"]')?.textContent).toContain("1 file changed · Reverted");
    expect(container.querySelector('[data-changed-files-card="r-3"]')?.textContent).toContain("1 file changed");
    expect(container.querySelector('[data-changed-files-card="r-3"]')?.textContent).not.toContain("Reverted");
  });

  it("bounds reverted turns without preloaded checkpoints, preserves multi-epoch reverts, and toggles on Undo-of-Undo", async () => {
    const world = demoWorld();
    const t0 = "2026-12-01T10:00:00.000Z";
    const card = makeCard("t-rb-edge");
    const lines: LogLine[] = [
      makeLine(1, t0, { type: "run.started", runId: "r-1", inputIds: ["i1"], generation: 1, engineRef: null }),
      makeLine(2, t0, { type: "run.finished", runId: "r-1", outcome: "completed" }),
      makeLine(3, t0, { type: "run.started", runId: "r-2", inputIds: ["i2"], generation: 1, engineRef: null }),
      makeLine(4, t0, { type: "run.finished", runId: "r-2", outcome: "completed" }),
    ];
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    client.watchThread(card.id);
    vi.spyOn(toastManager, "add").mockReturnValue("toast-edge");
    await new Promise((r) => setTimeout(r, 30));

    // Rollback without preloaded checkpointsByThread or completedRunCount -> derives bound from thread lines so turn 3 is NOT marked reverted.
    const res1 = await executeCheckpointRollback({
      client,
      threadId: card.id,
      turn: 1,
      restoreFiles: true,
    });
    expect(res1.ok).toBe(true);
    const state1 = useCheckpointRollbackStore.getState().revertedByThread[card.id];
    expect(isTurnSummaryReverted({ runId: "r-1", checkpointTurnCount: 1 }, state1)).toBe(false);
    expect(isTurnSummaryReverted({ runId: "r-2", checkpointTurnCount: 2 }, state1)).toBe(true);
    expect(isTurnSummaryReverted({ runId: "r-3", checkpointTurnCount: 3 }, state1)).toBe(false);

    // Multi-epoch rollback: turns 3 & 4 run, then revert to Turn 3 -> Turn 2 stays reverted alongside Turn 4.
    useCheckpointRollbackStore.getState().setThreadCheckpoints(card.id, {
      isGitRepo: true,
      loaded: true,
      turns: [
        { turn: 0, runId: null, status: "ready", capturedAt: t0 },
        { turn: 1, runId: "r-1", status: "ready", capturedAt: t0 },
        { turn: 2, runId: "r-2", status: "ready", capturedAt: t0 },
        { turn: 3, runId: "r-3", status: "ready", capturedAt: t0 },
        { turn: 4, runId: "r-4", status: "ready", capturedAt: t0 },
      ],
    });
    const res2 = await executeCheckpointRollback({
      client,
      threadId: card.id,
      turn: 3,
      restoreFiles: true,
      completedRunCount: 4,
    });
    expect(res2.ok).toBe(true);
    const state2 = useCheckpointRollbackStore.getState().revertedByThread[card.id];
    expect(isTurnSummaryReverted({ runId: "r-2", checkpointTurnCount: 2 }, state2)).toBe(true);
    expect(isTurnSummaryReverted({ runId: "r-3", checkpointTurnCount: 3 }, state2)).toBe(false);
    expect(isTurnSummaryReverted({ runId: "r-4", checkpointTurnCount: 4 }, state2)).toBe(true);

    // Undo swaps back to state1 (Turn 4 active, Turn 2 reverted), and a second Undo (real-host Undo-of-Undo) restores state2 (both Turn 2 and Turn 4 reverted).
    await executeCheckpointRollback({ client, threadId: card.id, restoreFiles: true, undo: true });
    const afterFirstUndo = useCheckpointRollbackStore.getState().revertedByThread[card.id];
    expect(isTurnSummaryReverted({ runId: "r-2", checkpointTurnCount: 2 }, afterFirstUndo)).toBe(true);
    expect(isTurnSummaryReverted({ runId: "r-4", checkpointTurnCount: 4 }, afterFirstUndo)).toBe(false);

    vi.spyOn(client, "revertCheckpoint").mockResolvedValueOnce({
      ok: true,
      value: {
        checkpointRevert: {
          threadId: card.id,
          restoredFiles: true,
          restoredCommit: "undo-of-undo",
          undoAvailable: true,
        },
      },
    } as unknown as { type: "command_result"; reqId: string; ok: boolean; value?: import("@goat2/contracts-rs").CommandValue; error?: import("@goat2/contracts-rs").CommandError; });
    const secondUndoRes = await executeCheckpointRollback({ client, threadId: card.id, restoreFiles: true, undo: true });
    expect(secondUndoRes.ok).toBe(true);
    const afterSecondUndo = useCheckpointRollbackStore.getState().revertedByThread[card.id];
    expect(isTurnSummaryReverted({ runId: "r-2", checkpointTurnCount: 2 }, afterSecondUndo)).toBe(true);
    expect(isTurnSummaryReverted({ runId: "r-4", checkpointTurnCount: 4 }, afterSecondUndo)).toBe(true);

    // Restoring checkpoint 4 (from a later epoch after Turn 2 was already reverted) keeps Turn 2 reverted while Turn 4 becomes active.
    const resRestore4 = await executeCheckpointRollback({
      client,
      threadId: card.id,
      turn: 4,
      restoreFiles: true,
      completedRunCount: 4,
    });
    expect(resRestore4.ok).toBe(true);
    const stateAfterRestore4 = useCheckpointRollbackStore.getState().revertedByThread[card.id];
    expect(isTurnSummaryReverted({ runId: "r-1", checkpointTurnCount: 1 }, stateAfterRestore4)).toBe(false);
    expect(isTurnSummaryReverted({ runId: "r-2", checkpointTurnCount: 2 }, stateAfterRestore4)).toBe(true);
    expect(isTurnSummaryReverted({ runId: "r-3", checkpointTurnCount: 3 }, stateAfterRestore4)).toBe(false);
    expect(isTurnSummaryReverted({ runId: "r-4", checkpointTurnCount: 4 }, stateAfterRestore4)).toBe(false);

    // Unbounded null upToTurn never matches future turns by checkpointTurnCount alone.
    expect(
      isTurnSummaryReverted(
        { runId: "r-99", checkpointTurnCount: 99 },
        { epochs: [{ targetTurn: 1, upToTurn: null, revertedRunIds: [] }] },
      ),
    ).toBe(false);
  });

  it("preserves Turn 2 as Reverted when restoring checkpoint 0 then checkpoint 3 captured without Turn 2", async () => {
    // 1. Pure transition chain: complete 1 & 2 -> restore 1 -> complete 3 -> restore 0 -> restore 3.
    const afterRestore1 = applyRevertedCheckpoint({
      previous: null,
      effectiveTurn: 1,
      upToTurn: 2,
      revertedRunIds: ["r-2"],
    });
    const afterRestore0 = applyRevertedCheckpoint({
      previous: afterRestore1,
      effectiveTurn: 0,
      upToTurn: 3,
      revertedRunIds: ["r-1", "r-2", "r-3"],
    });
    expect(isTurnSummaryReverted({ runId: "r-1", checkpointTurnCount: 1 }, afterRestore0)).toBe(true);
    expect(isTurnSummaryReverted({ runId: "r-2", checkpointTurnCount: 2 }, afterRestore0)).toBe(true);
    expect(isTurnSummaryReverted({ runId: "r-3", checkpointTurnCount: 3 }, afterRestore0)).toBe(true);

    const afterRestore3 = applyRevertedCheckpoint({
      previous: afterRestore0,
      effectiveTurn: 3,
      upToTurn: 3,
      revertedRunIds: [],
    });
    expect(isTurnSummaryReverted({ runId: "r-1", checkpointTurnCount: 1 }, afterRestore3)).toBe(false);
    expect(isTurnSummaryReverted({ runId: "r-2", checkpointTurnCount: 2 }, afterRestore3)).toBe(true);
    expect(isTurnSummaryReverted({ runId: "r-3", checkpointTurnCount: 3 }, afterRestore3)).toBe(false);

    // Restoring checkpoint 2 (captured before the revert to 1) restores Turn 2 and reverts Turn 3;
    // restoring checkpoint 3 again brings back Turn 3 and keeps Turn 2 Reverted.
    const afterRestore2 = applyRevertedCheckpoint({
      previous: afterRestore3,
      effectiveTurn: 2,
      upToTurn: 3,
      revertedRunIds: ["r-3"],
    });
    expect(isTurnSummaryReverted({ runId: "r-1", checkpointTurnCount: 1 }, afterRestore2)).toBe(false);
    expect(isTurnSummaryReverted({ runId: "r-2", checkpointTurnCount: 2 }, afterRestore2)).toBe(false);
    expect(isTurnSummaryReverted({ runId: "r-3", checkpointTurnCount: 3 }, afterRestore2)).toBe(true);

    const backTo3 = applyRevertedCheckpoint({
      previous: afterRestore2,
      effectiveTurn: 3,
      upToTurn: 3,
      revertedRunIds: [],
    });
    expect(isTurnSummaryReverted({ runId: "r-1", checkpointTurnCount: 1 }, backTo3)).toBe(false);
    expect(isTurnSummaryReverted({ runId: "r-2", checkpointTurnCount: 2 }, backTo3)).toBe(true);
    expect(isTurnSummaryReverted({ runId: "r-3", checkpointTurnCount: 3 }, backTo3)).toBe(false);

    // 2. Store + reload + Undo-before-turn-3 control case via executeCheckpointRollback.
    const world = demoWorld();
    const t0 = "2026-12-01T10:00:00.000Z";
    const cardA = makeCard("t-rb-0-then-3");
    const cardB = makeCard("t-rb-undo-then-3");
    world.threads[cardA.id] = { card: cardA, lines: [] };
    world.threads[cardB.id] = { card: cardB, lines: [] };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    client.watchThread(cardA.id);
    client.watchThread(cardB.id);
    vi.spyOn(toastManager, "add").mockReturnValue("toast-0-3");
    await new Promise((r) => setTimeout(r, 30));

    // Thread A: restore 1 at 2 turns -> turn 3 runs -> restore 0 -> reload -> restore 3 -> Turn 2 stays Reverted.
    useCheckpointRollbackStore.getState().setThreadCheckpoints(cardA.id, {
      isGitRepo: true,
      loaded: true,
      turns: [
        { turn: 0, runId: null, status: "ready", capturedAt: t0 },
        { turn: 1, runId: "r-1", status: "ready", capturedAt: t0 },
        { turn: 2, runId: "r-2", status: "ready", capturedAt: t0 },
      ],
    });
    expect(
      (await executeCheckpointRollback({ client, threadId: cardA.id, turn: 1, restoreFiles: true, completedRunCount: 2 })).ok,
    ).toBe(true);
    useCheckpointRollbackStore.getState().setThreadCheckpoints(cardA.id, {
      isGitRepo: true,
      loaded: true,
      turns: [
        { turn: 0, runId: null, status: "ready", capturedAt: t0 },
        { turn: 1, runId: "r-1", status: "ready", capturedAt: t0 },
        { turn: 2, runId: "r-2", status: "ready", capturedAt: t0 },
        { turn: 3, runId: "r-3", status: "ready", capturedAt: t0 },
      ],
    });
    expect(
      (await executeCheckpointRollback({ client, threadId: cardA.id, turn: 0, restoreFiles: true, completedRunCount: 3 })).ok,
    ).toBe(true);

    // Simulate reload from localStorage before restoring checkpoint 3.
    vi.resetModules();
    const reloaded = await import("../state/checkpointRollback.ts");
    reloaded.useCheckpointRollbackStore.getState().setThreadCheckpoints(cardA.id, {
      isGitRepo: true,
      loaded: true,
      turns: [
        { turn: 0, runId: null, status: "ready", capturedAt: t0 },
        { turn: 1, runId: "r-1", status: "ready", capturedAt: t0 },
        { turn: 2, runId: "r-2", status: "ready", capturedAt: t0 },
        { turn: 3, runId: "r-3", status: "ready", capturedAt: t0 },
      ],
    });
    expect(
      (
        await reloaded.executeCheckpointRollback({
          client,
          threadId: cardA.id,
          turn: 3,
          restoreFiles: true,
          completedRunCount: 3,
        })
      ).ok,
    ).toBe(true);
    const reloadedStateA = reloaded.useCheckpointRollbackStore.getState().revertedByThread[cardA.id];
    expect(reloaded.isTurnSummaryReverted({ runId: "r-1", checkpointTurnCount: 1 }, reloadedStateA)).toBe(false);
    expect(reloaded.isTurnSummaryReverted({ runId: "r-2", checkpointTurnCount: 2 }, reloadedStateA)).toBe(true);
    expect(reloaded.isTurnSummaryReverted({ runId: "r-3", checkpointTurnCount: 3 }, reloadedStateA)).toBe(false);

    // Thread B (control): restore 1 at 2 turns -> Undo (Turn 2 back on disk) -> turn 3 runs -> restore 0 -> restore 3 -> Turn 2 is NOT Reverted.
    reloaded.useCheckpointRollbackStore.getState().setThreadCheckpoints(cardB.id, {
      isGitRepo: true,
      loaded: true,
      turns: [
        { turn: 0, runId: null, status: "ready", capturedAt: t0 },
        { turn: 1, runId: "r-1", status: "ready", capturedAt: t0 },
        { turn: 2, runId: "r-2", status: "ready", capturedAt: t0 },
      ],
    });
    expect(
      (await reloaded.executeCheckpointRollback({ client, threadId: cardB.id, turn: 1, restoreFiles: true, completedRunCount: 2 })).ok,
    ).toBe(true);
    expect(
      (await reloaded.executeCheckpointRollback({ client, threadId: cardB.id, restoreFiles: true, undo: true })).ok,
    ).toBe(true);
    reloaded.useCheckpointRollbackStore.getState().setThreadCheckpoints(cardB.id, {
      isGitRepo: true,
      loaded: true,
      turns: [
        { turn: 0, runId: null, status: "ready", capturedAt: t0 },
        { turn: 1, runId: "r-1", status: "ready", capturedAt: t0 },
        { turn: 2, runId: "r-2", status: "ready", capturedAt: t0 },
        { turn: 3, runId: "r-3", status: "ready", capturedAt: t0 },
      ],
    });
    expect(
      (await reloaded.executeCheckpointRollback({ client, threadId: cardB.id, turn: 0, restoreFiles: true, completedRunCount: 3 })).ok,
    ).toBe(true);
    expect(
      (await reloaded.executeCheckpointRollback({ client, threadId: cardB.id, turn: 3, restoreFiles: true, completedRunCount: 3 })).ok,
    ).toBe(true);
    const reloadedStateB = reloaded.useCheckpointRollbackStore.getState().revertedByThread[cardB.id];
    expect(reloaded.isTurnSummaryReverted({ runId: "r-1", checkpointTurnCount: 1 }, reloadedStateB)).toBe(false);
    expect(reloaded.isTurnSummaryReverted({ runId: "r-2", checkpointTurnCount: 2 }, reloadedStateB)).toBe(false);
    expect(reloaded.isTurnSummaryReverted({ runId: "r-3", checkpointTurnCount: 3 }, reloadedStateB)).toBe(false);

    // 3. Long checkpoint history (> 32 restores) never drops Turn 2's Reverted badge.
    let state = applyRevertedCheckpoint({
      previous: null,
      effectiveTurn: 1,
      upToTurn: 2,
      revertedRunIds: ["r-2"],
    });
    for (let step = 1; step <= 40; step += 1) {
      const latestTurn = 2 + step * 2;
      const keepTurn = latestTurn - 1;
      state = applyRevertedCheckpoint({
        previous: state,
        effectiveTurn: keepTurn,
        upToTurn: latestTurn,
        revertedRunIds: [`r-${latestTurn}`],
      });
    }
    expect(isTurnSummaryReverted({ runId: "r-1", checkpointTurnCount: 1 }, state)).toBe(false);
    expect(isTurnSummaryReverted({ runId: "r-2", checkpointTurnCount: 2 }, state)).toBe(true);
    expect(isTurnSummaryReverted({ runId: "r-82", checkpointTurnCount: 82 }, state)).toBe(true);
    expect(isTurnSummaryReverted({ runId: "r-81", checkpointTurnCount: 81 }, state)).toBe(false);
  });
});
