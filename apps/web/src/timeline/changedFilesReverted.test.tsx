// @vitest-environment jsdom
import { act } from "react";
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

const t0 = "2026-12-01T10:00:00.000Z";

function checkpoints(lastTurn: number) {
  return {
    isGitRepo: true,
    loaded: true,
    turns: Array.from({ length: lastTurn + 1 }, (_, turn) => ({
      turn,
      runId: turn === 0 ? null : `r-${turn}`,
      status: "ready" as const,
      capturedAt: t0,
    })),
  };
}

function expectReverted(
  state: Parameters<typeof isTurnSummaryReverted>[1],
  turns: Record<number, boolean>,
  check = isTurnSummaryReverted,
) {
  for (const [turn, expected] of Object.entries(turns)) {
    expect(check({ runId: `r-${turn}`, checkpointTurnCount: Number(turn) }, state), `turn ${turn}`).toBe(expected);
  }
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
    const t1 = "2026-12-01T10:02:00.000Z";
    const card: ThreadCard = {
      ...makeCard("t-rb-cards"),
      lastRun: { runId: "r-2", outcome: "completed", finishedAt: t1 },
    } as unknown as ThreadCard;
    const edits = [
      { turn: 1, at: t0, name: "first", prompt: "Edit first file", additions: 3, deletions: 1 },
      { turn: 2, at: t1, name: "second", prompt: "Edit second file", additions: 5, deletions: 2 },
      { turn: 3, at: "2026-12-01T10:04:00.000Z", name: "third", prompt: "New edit", additions: 2, deletions: 0 },
    ];
    function editLines({ turn, at, name, prompt, additions, deletions }: typeof edits[number]): LogLine[] {
      const runId = `r-${turn}`;
      const inputId = `in-${turn}`;
      const seq = (turn - 1) * 5;
      return [
        makeLine(seq + 1, at, { type: "run.started", runId, inputIds: [inputId], generation: 1, engineRef: null }),
        makeLine(seq + 2, at, {
          type: "input.accepted", inputId, text: prompt, mode: "followup", from: { kind: "user" },
        } as unknown as Parameters<typeof makeLine>[2]),
        makeLine(seq + 3, at, {
          type: "item.completed", runId, engineLocator: null,
          item: makeItem(card.id, runId, `fc-${turn}`, at, {
            type: "file_change", fileName: `src/${name}.ts`, additions, deletions,
          }),
        }),
        makeLine(seq + 4, at, {
          type: "item.completed", runId, engineLocator: null,
          item: makeItem(card.id, runId, `am-${turn}`, at, {
            type: "assistant_message", messageId: `m-a${turn}`, text: `Updated ${name} file.`, streaming: false,
          }),
        }),
        makeLine(seq + 5, at, { type: "run.finished", runId, outcome: "completed" }),
      ];
    }
    const twoTurns = edits.slice(0, 2).flatMap(editLines);
    world.threads[card.id] = { card, lines: [...twoTurns] };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const checkpoint = ({ turn, at, additions, deletions }: typeof edits[number]) => ({
      turn, runId: `r-${turn}`, status: "ready", capturedAt: at, files: { count: 1, additions, deletions },
    });
    let hostTurns = [
      { turn: 0, runId: null, status: "ready", capturedAt: t0, files: { count: 0, additions: 0, deletions: 0 } },
      ...edits.slice(0, 2).map(checkpoint),
    ];
    vi.spyOn(client, "vcsDiff").mockImplementation(async ({ runId }) => {
      const edit = edits.find(({ turn }) => `r-${turn}` === runId);
      return {
        scope: "turn",
        state: "ready",
        ...(runId ? { runId } : {}),
        files: edit ? [{
          path: `src/${edit.name}.ts`, previousPath: null, changeType: "change",
          additions: edit.additions, deletions: edit.deletions,
        }] : [],
        totals: edit ? checkpoint(edit).files : { count: 0, additions: 0, deletions: 0 },
        turns: hostTurns,
      };
    });
    vi.spyOn(toastManager, "add").mockReturnValue("toast-reverted-cards");

    await new Promise((r) => setTimeout(r, 30));

    const changedCard = (turn: number) => container.querySelector(`[data-changed-files-card="r-${turn}"]`);
    const renderTimeline = (lines: LogLine[]) => root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <V1I18n>
          <V1ThreadTimeline threadId={card.id} cwd="/repo" lines={lines} streaming={{}} onOpenThread={vi.fn()} />
        </V1I18n>
      </HostProvider>,
    );
    const showTurns = (lines: LogLine[]) => act(async () => {
      renderTimeline(lines);
      await new Promise((r) => setTimeout(r, 40));
    });
    const rollback = (options: { turn: number; completedRunCount: number; restoreFiles: boolean } |
      { undo: true; restoreFiles: true }) => act(async () => {
      const result = await executeCheckpointRollback({ client, threadId: card.id, ...options });
      expect(result.ok).toBe(true);
    });

    await showTurns(twoTurns);
    expect(changedCard(1)?.textContent).toContain("1 file changed");
    expect(changedCard(1)?.textContent).not.toContain("Reverted");
    expect(changedCard(2)?.textContent).toContain("1 file changed");
    expect(changedCard(2)?.textContent).not.toContain("Reverted");

    // Conversation-only rollback (restoreFiles: false) does NOT mark changed files as reverted.
    await rollback({ turn: 1, restoreFiles: false, completedRunCount: 2 });
    expect(changedCard(2)?.textContent).not.toContain("Reverted");

    // Revert files to turn 1 -> turn 2 card shows Reverted, turn 1 stays active.
    await rollback({ turn: 1, restoreFiles: true, completedRunCount: 2 });
    expect(changedCard(1)?.textContent).not.toContain("Reverted");
    expect(changedCard(2)?.textContent).toContain("1 file changed · Reverted");
    expect(changedCard(2)?.getAttribute("data-changed-files-reverted")).toBe("true");

    // Verify KO translation through webT.
    act(() => {
      setWebLocaleForTest("ko");
      renderTimeline(twoTurns);
    });
    expect(changedCard(2)?.textContent).toContain("파일 1개 변경됨 · 되돌림");
    act(() => {
      setWebLocaleForTest("en");
      renderTimeline(twoTurns);
    });

    // Dismissing the Undo strip does NOT clear the reverted marker.
    act(() => {
      useCheckpointRollbackStore.getState().clearUndoAvailable(card.id, { dismissed: true });
    });
    expect(changedCard(2)?.textContent).toContain("1 file changed · Reverted");

    // Undo restores pre-revert files and clears Reverted on turn 2.
    await rollback({ restoreFiles: true, undo: true });
    expect(changedCard(2)?.textContent).not.toContain("Reverted");
    expect(changedCard(2)?.getAttribute("data-changed-files-reverted")).toBeNull();

    // Revert to turn 1 again, then complete turn 3 -> turn 2 stays Reverted, turn 3 is active.
    await rollback({ turn: 1, restoreFiles: true, completedRunCount: 2 });
    hostTurns = [...hostTurns, checkpoint(edits[2]!)];
    await showTurns([...twoTurns, ...editLines(edits[2]!)]);
    expect(changedCard(1)?.textContent).not.toContain("Reverted");
    expect(changedCard(2)?.textContent).toContain("1 file changed · Reverted");
    expect(changedCard(3)?.textContent).toContain("1 file changed");
    expect(changedCard(3)?.textContent).not.toContain("Reverted");
  });

  it("bounds reverted turns without preloaded checkpoints, preserves multi-epoch reverts, and toggles on Undo-of-Undo", async () => {
    const world = demoWorld();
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
      client, threadId: card.id, turn: 1, restoreFiles: true,
    });
    expect(res1.ok).toBe(true);
    const state1 = useCheckpointRollbackStore.getState().revertedByThread[card.id];
    expectReverted(state1, { 1: false, 2: true, 3: false });

    // Multi-epoch rollback: turns 3 & 4 run, then revert to Turn 3 -> Turn 2 stays reverted alongside Turn 4.
    useCheckpointRollbackStore.getState().setThreadCheckpoints(card.id, checkpoints(4));
    const res2 = await executeCheckpointRollback({
      client, threadId: card.id, turn: 3, restoreFiles: true, completedRunCount: 4,
    });
    expect(res2.ok).toBe(true);
    const state2 = useCheckpointRollbackStore.getState().revertedByThread[card.id];
    expectReverted(state2, { 2: true, 3: false, 4: true });

    // Undo swaps back to state1 (Turn 4 active, Turn 2 reverted), and a second Undo (real-host Undo-of-Undo) restores state2 (both Turn 2 and Turn 4 reverted).
    await executeCheckpointRollback({ client, threadId: card.id, restoreFiles: true, undo: true });
    const afterFirstUndo = useCheckpointRollbackStore.getState().revertedByThread[card.id];
    expectReverted(afterFirstUndo, { 2: true, 4: false });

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
    expectReverted(afterSecondUndo, { 2: true, 4: true });

    // Restoring checkpoint 4 (from a later epoch after Turn 2 was already reverted) keeps Turn 2 reverted while Turn 4 becomes active.
    const resRestore4 = await executeCheckpointRollback({
      client, threadId: card.id, turn: 4, restoreFiles: true, completedRunCount: 4,
    });
    expect(resRestore4.ok).toBe(true);
    const stateAfterRestore4 = useCheckpointRollbackStore.getState().revertedByThread[card.id];
    expectReverted(stateAfterRestore4, { 1: false, 2: true, 3: false, 4: false });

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
    function restore(
      previous: ReturnType<typeof applyRevertedCheckpoint>,
      effectiveTurn: number,
      upToTurn: number,
      revertedRunIds: string[],
    ) {
      return applyRevertedCheckpoint({ previous, effectiveTurn, upToTurn, revertedRunIds });
    }
    const afterRestore1 = restore(null, 1, 2, ["r-2"]);
    const afterRestore0 = restore(afterRestore1, 0, 3, ["r-1", "r-2", "r-3"]);
    expectReverted(afterRestore0, { 1: true, 2: true, 3: true });

    const afterRestore3 = restore(afterRestore0, 3, 3, []);
    expectReverted(afterRestore3, { 1: false, 2: true, 3: false });

    // Restoring checkpoint 2 (captured before the revert to 1) restores Turn 2 and reverts Turn 3;
    // restoring checkpoint 3 again brings back Turn 3 and keeps Turn 2 Reverted.
    const afterRestore2 = restore(afterRestore3, 2, 3, ["r-3"]);
    expectReverted(afterRestore2, { 1: false, 2: false, 3: true });

    const backTo3 = restore(afterRestore2, 3, 3, []);
    expectReverted(backTo3, { 1: false, 2: true, 3: false });

    // 2. Store + reload + Undo-before-turn-3 control case via executeCheckpointRollback.
    const world = demoWorld();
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

    const rollback = async (
      execute: typeof executeCheckpointRollback,
      threadId: string,
      target: { turn: number; completedRunCount: number } | { undo: true },
    ) => {
      expect((await execute({ client, threadId, restoreFiles: true, ...target })).ok).toBe(true);
    };

    // Thread A restores 1, completes 3 and restores 0. Reload before restoring 3.
    useCheckpointRollbackStore.getState().setThreadCheckpoints(cardA.id, checkpoints(2));
    await rollback(executeCheckpointRollback, cardA.id, { turn: 1, completedRunCount: 2 });
    useCheckpointRollbackStore.getState().setThreadCheckpoints(cardA.id, checkpoints(3));
    await rollback(executeCheckpointRollback, cardA.id, { turn: 0, completedRunCount: 3 });

    vi.resetModules();
    const reloaded = await import("../state/checkpointRollback.ts");
    const store = reloaded.useCheckpointRollbackStore;
    store.getState().setThreadCheckpoints(cardA.id, checkpoints(3));
    await rollback(reloaded.executeCheckpointRollback, cardA.id, { turn: 3, completedRunCount: 3 });
    const reloadedStateA = store.getState().revertedByThread[cardA.id];
    expectReverted(reloadedStateA, { 1: false, 2: true, 3: false }, reloaded.isTurnSummaryReverted);

    // Thread B undoes the rollback before turn 3, so restoring 3 also brings back turn 2.
    store.getState().setThreadCheckpoints(cardB.id, checkpoints(2));
    await rollback(reloaded.executeCheckpointRollback, cardB.id, { turn: 1, completedRunCount: 2 });
    await rollback(reloaded.executeCheckpointRollback, cardB.id, { undo: true });
    store.getState().setThreadCheckpoints(cardB.id, checkpoints(3));
    await rollback(reloaded.executeCheckpointRollback, cardB.id, { turn: 0, completedRunCount: 3 });
    await rollback(reloaded.executeCheckpointRollback, cardB.id, { turn: 3, completedRunCount: 3 });
    const reloadedStateB = store.getState().revertedByThread[cardB.id];
    expectReverted(reloadedStateB, { 1: false, 2: false, 3: false }, reloaded.isTurnSummaryReverted);

    // 3. Long checkpoint history (> 32 restores) never drops Turn 2's Reverted badge.
    let state = restore(null, 1, 2, ["r-2"]);
    for (let step = 1; step <= 40; step += 1) {
      const latestTurn = 2 + step * 2;
      const keepTurn = latestTurn - 1;
      state = restore(state, keepTurn, latestTurn, [`r-${latestTurn}`]);
    }
    expectReverted(state, { 1: false, 2: true, 82: true, 81: false });
  });
});
