// backlog P1.md:318 (marker half): a host with checkpointRevertMarkers marks the turns a checkpoint
// file restore undid in the thread's turn list (TurnCheckpoint.reverted); that mark decides, so another
// client or a reload sees the same reverted turns. An older host does not mark them, and before the list
// loads there is nothing to read: undefined, and the browser's own record decides as before.
import { describe, expect, it } from "vitest";
import type { TurnCheckpoint } from "../../../../host/wire.ts";
import { hostRevertedMark } from "./turnDiffFromHost.ts";

const turns: ReadonlyArray<TurnCheckpoint> = [
  { turn: 1, runId: "run-1", status: "ready", capturedAt: "2026-12-05T00:00:00Z" },
  { turn: 2, runId: "run-2", status: "ready", capturedAt: "2026-12-05T00:01:00Z", reverted: true },
] as ReadonlyArray<TurnCheckpoint>;

describe("hostRevertedMark", () => {
  it("answers from the host's marks when the host keeps them", () => {
    expect(hostRevertedMark(turns, "run-2", true)).toBe(true);
    expect(hostRevertedMark(turns, "run-1", true)).toBe(false);
  });

  it("leaves it to the browser's record for a host without marks, or before the list loaded", () => {
    expect(hostRevertedMark(turns, "run-2", false)).toBeUndefined();
    expect(hostRevertedMark(turns, "run-2", null)).toBeUndefined();
    expect(hostRevertedMark(undefined, "run-2", true)).toBeUndefined();
  });
});
