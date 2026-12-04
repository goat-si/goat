import { beforeEach, expect, it, vi } from "vitest";
import type { HostClient } from "../../../host/client.ts";
import type { DiffList } from "../../../host/wire.ts";
import { refreshThreadCheckpoints, useCheckpointRollbackStore } from "./checkpointRollback.ts";

beforeEach(() => useCheckpointRollbackStore.getState().resetForTests());

it("does not publish a cancelled scope's late checkpoint response", async () => {
  let resolve!: (list: DiffList) => void;
  const client = {
    getSnapshot: () => ({ connection: "open" }),
    vcsDiff: vi.fn(() => new Promise<DiffList>((r) => { resolve = r; })),
  } as unknown as HostClient;
  let current = true;
  const refresh = refreshThreadCheckpoints({ client, threadId: "old", isCurrent: () => current });
  current = false;
  resolve({ scope: "turn", state: "ready", files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns: [], restoreSafety: { externalEditCount: 0, externalEditPaths: [], truncated: false } });
  await expect(refresh).rejects.toThrow("cancelled");
  expect(useCheckpointRollbackStore.getState().checkpointsByThread.old).toBeUndefined();
});

it("rejects a failed refresh rather than returning cached safety", async () => {
  useCheckpointRollbackStore.getState().setThreadCheckpoints("thread", { turns: [], isGitRepo: true, restoreSafety: { externalEditCount: 0, externalEditPaths: [], truncated: false } });
  const client = {
    getSnapshot: () => ({ connection: "open" }),
    vcsDiff: vi.fn().mockRejectedValue(new Error("offline")),
  } as unknown as HostClient;
  await expect(refreshThreadCheckpoints({ client, threadId: "thread" })).rejects.toThrow("offline");
});
