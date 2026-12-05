// @vitest-environment jsdom
// backlog P1.md:318 (marker half): the thread's turn list (and so which turns the host marks reverted) is
// read again when the window comes back and when the connection reopens, so a revert or Undo made on
// another client shows without a reload; the list shown is not reset to loading for it.
import { createElement, act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../../../host/client.ts";
import type { DiffList } from "../../../host/wire.ts";
import { useCheckpointRollbackStore, useThreadCheckpoints } from "./checkpointRollback.ts";

function diffList(reverted: boolean): DiffList {
  return {
    state: "ready",
    scope: "turn",
    turns: [
      { turn: 1, runId: "run-1", status: "ready", capturedAt: "2026-12-05T00:00:00Z" },
      { turn: 2, runId: "run-2", status: "ready", capturedAt: "2026-12-05T00:01:00Z", ...(reverted ? { reverted: true } : {}) },
    ],
    files: [],
    totals: { count: 0, additions: 0, deletions: 0 },
    hasUndo: false,
    restoreSafety: { externalEditCount: 0, externalEditPaths: [] },
  } as unknown as DiffList;
}

function fakeClient(lists: DiffList[]) {
  let connection: "open" | "closed" = "open";
  const listeners = new Set<() => void>();
  const vcsDiff = vi.fn(async () => lists[Math.min(vcsDiff.mock.calls.length - 1, lists.length - 1)]!);
  const client = {
    subscribe: (cb: () => void) => { listeners.add(cb); return () => listeners.delete(cb); },
    getSnapshot: () => ({ connection }),
    vcsDiff,
  } as unknown as HostClient;
  const setConnection = (next: "open" | "closed") => { connection = next; for (const l of listeners) l(); };
  return { client, vcsDiff, setConnection };
}

function Probe(props: { client: HostClient }) {
  useThreadCheckpoints({ client: props.client, threadId: "thr-1", cwd: "/repo", enabled: true, completedRunCount: 2, rollbackEpoch: 0 });
  return null;
}

const flush = () => act(async () => { await new Promise((r) => setTimeout(r, 0)); });
const reverted = () => useCheckpointRollbackStore.getState().checkpointsByThread["thr-1"]?.turns.find((t) => t.runId === "run-2")?.reverted === true;

afterEach(() => { useCheckpointRollbackStore.getState().resetForTests(); });

describe("useThreadCheckpoints refresh", () => {
  it("reads the turn list again when the window comes back and when the connection reopens", async () => {
    const { client, vcsDiff, setConnection } = fakeClient([diffList(false), diffList(true), diffList(false)]);
    const root = createRoot(document.createElement("div"));
    await act(async () => { root.render(createElement(Probe, { client })); });
    await flush();
    expect(vcsDiff).toHaveBeenCalledTimes(1);
    expect(reverted()).toBe(false);

    await act(async () => { window.dispatchEvent(new Event("focus")); });
    await flush();
    expect(vcsDiff).toHaveBeenCalledTimes(2);
    expect(reverted()).toBe(true);
    expect(useCheckpointRollbackStore.getState().checkpointsByThread["thr-1"]?.loaded).toBe(true);

    await act(async () => { setConnection("closed"); });
    await act(async () => { setConnection("open"); });
    await flush();
    expect(vcsDiff).toHaveBeenCalledTimes(3);
    expect(reverted()).toBe(false);
    await act(async () => { root.unmount(); });
  });
});
