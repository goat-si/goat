// Part 2-02 §3.1-3.2: applying the previewed plan records the redo id for the inline strip, whose Undo and Redo both
// send checkpoint_redo with the latest id.
import { beforeEach, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import { applyCheckpointPlan, redoCheckpointRestore } from "./checkpointPlanRestore.ts";
import { refreshThreadCheckpoints, useCheckpointRollbackStore } from "./checkpointRollback.ts";

beforeEach(() => useCheckpointRollbackStore.getState().resetForTests());

const fakeClient = (answers: { restore?: unknown[]; redo?: unknown[] }) => {
  const restore = vi.fn();
  for (const a of answers.restore ?? []) restore.mockResolvedValueOnce(a);
  const redo = vi.fn();
  for (const a of answers.redo ?? []) redo.mockResolvedValueOnce(a);
  return {
    restore,
    redo,
    client: {
      getSnapshot: () => ({ connection: "open", state: { cards: { t: { id: "t", status: "idle" } }, threads: {} } }),
      checkpointRestore: restore,
      checkpointRedo: redo,
      vcsDiff: vi.fn().mockRejectedValue(new Error("not needed")),
    } as unknown as HostClient,
  };
};

const restored = (redoId: string) => ({ status: "restored", redoId, created: 0, modified: 1, deleted: 0 });

it("applies the previewed plan and offers Undo, then Redo, each with the latest redo id", async () => {
  const { client, restore, redo } = fakeClient({ restore: [{ ...restored("r1"), planHash: "h" }], redo: [restored("r2"), restored("r3")] });
  await expect(applyCheckpointPlan({ client, threadId: "t", turn: 2, planHash: "h" })).resolves.toEqual({ ok: true });
  expect(restore).toHaveBeenCalledWith({ threadId: "t", checkpointId: "turn:2", dryRun: false, expectedPlanHash: "h" });
  let undo = useCheckpointRollbackStore.getState().undoByThread.t!;
  expect(undo).toMatchObject({ redoId: "r1", redoPhase: "restored", label: "Turn 2", targetTurn: 2 });

  await expect(redoCheckpointRestore({ client, threadId: "t", undo })).resolves.toBe(true);
  expect(redo).toHaveBeenLastCalledWith({ threadId: "t", redoId: "r1" });
  undo = useCheckpointRollbackStore.getState().undoByThread.t!;
  expect(undo).toMatchObject({ redoId: "r2", redoPhase: "undone" });

  await expect(redoCheckpointRestore({ client, threadId: "t", undo })).resolves.toBe(true);
  expect(redo).toHaveBeenLastCalledWith({ threadId: "t", redoId: "r2" });
  expect(useCheckpointRollbackStore.getState().undoByThread.t).toMatchObject({ redoId: "r3", redoPhase: "restored" });
  expect(useCheckpointRollbackStore.getState().revertingByThread.t).toBe(false);
});

it("answers stale for a plan the working tree no longer matches and records nothing", async () => {
  const { client } = fakeClient({ restore: [{ status: "refused", refusal: { reason: "stalePlan", message: "Files changed since the preview.", expectedPlanHash: "h", actualPlanHash: "g" } }] });
  await expect(applyCheckpointPlan({ client, threadId: "t", turn: 0, planHash: "h" })).resolves.toMatchObject({ ok: false, stale: true });
  expect(useCheckpointRollbackStore.getState().undoByThread.t).toBeUndefined();
});

it("drops the strip when the host says the redo record is no longer the latest", async () => {
  const { client } = fakeClient({ restore: [{ ...restored("r1"), planHash: "h" }], redo: [{ status: "refused", refusal: { reason: "redoUnavailable", message: "A turn ran since." } }] });
  await applyCheckpointPlan({ client, threadId: "t", turn: 1, planHash: "h" });
  const undo = useCheckpointRollbackStore.getState().undoByThread.t!;
  await expect(redoCheckpointRestore({ client, threadId: "t", undo })).resolves.toBe(false);
  expect(useCheckpointRollbackStore.getState().undoByThread.t).toBeUndefined();
});

it("hydrates redoPhase from DiffList after a reload so Undo and Redo never swap", async () => {
  const client = {
    getSnapshot: () => ({ connection: "open", state: { cards: { t: { id: "t", status: "idle" } }, threads: {} } }),
    vcsDiff: vi.fn().mockResolvedValue({
      scope: "working",
      state: "ready",
      files: [],
      totals: { count: 0, additions: 0, deletions: 0 },
      turns: [],
      hasUndo: false,
      restoreSafety: { externalEditCount: 0, externalEditPaths: [], truncated: false },
      redoId: "r2",
      redoPhase: "undone",
    }),
  } as unknown as HostClient;
  await refreshThreadCheckpoints({ client, threadId: "t" });
  expect(useCheckpointRollbackStore.getState().undoByThread.t).toMatchObject({
    redoId: "r2",
    redoPhase: "undone",
    durable: true,
  });
});
