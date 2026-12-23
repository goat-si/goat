// @vitest-environment jsdom
// backlog P1.md:318 (marker half): the thread's turn list (and so which turns the host marks reverted) is
// read again when the window comes back and when the connection reopens, so a revert or Undo made on
// another client shows without a reload; the list shown is not reset to loading for it.
import { createElement, act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import type { DiffList } from "../host/wire.ts";
import { noteIdleReclaimCandidate } from "../lib/idleMemoryReclaim.ts";
import { useCheckpointRollbackStore, useThreadCheckpoints } from "./checkpointRollback.ts";
import { MAX_CHECKPOINT_THREADS } from "./checkpointThreadLimit.ts";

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

function answeredList(state: "unavailable" | "waiting_for_checkpoint" | "ready", extra: Partial<Record<string, unknown>> = {}): DiffList {
  return { ...(diffList(false) as unknown as Record<string, unknown>), state, ...extra } as unknown as DiffList;
}

function Loader(props: { client: HostClient }) {
  useThreadCheckpoints({ client: props.client, threadId: "thr-1", cwd: "/repo", enabled: true, completedRunCount: 3, rollbackEpoch: 0 });
  return null;
}

const shown = () => useCheckpointRollbackStore.getState().checkpointsByThread["thr-1"];

describe("useThreadCheckpoints answers", () => {
  it("keeps earlier turns and shows no load error when the host answers the latest turn has no checkpoint", async () => {
    const { client } = fakeClient([answeredList("unavailable", { runId: "run-3", message: "This turn has no checkpoint." })]);
    const root = createRoot(document.createElement("div"));
    await act(async () => { root.render(createElement(Loader, { client })); });
    await flush();
    expect(shown()?.error).toBeNull();
    expect(shown()?.isGitRepo).toBe(true);
    expect(shown()?.loaded).toBe(true);
    expect(shown()?.turns.map((t) => t.runId)).toEqual(["run-1", "run-2"]);
    await act(async () => { root.unmount(); });
  });

  it("still reports a load error when the host could not read the thread's checkpoints", async () => {
    const { client } = fakeClient([answeredList("unavailable", { turns: [], hasUndo: undefined, restoreSafety: undefined, message: "worktree missing" })]);
    const root = createRoot(document.createElement("div"));
    await act(async () => { root.render(createElement(Loader, { client })); });
    await flush();
    expect(shown()?.error).toBe("worktree missing");
    expect(shown()?.turns).toEqual([]);
    await act(async () => { root.unmount(); });
  });

  it("reports a load error when the read itself fails", async () => {
    const client = {
      subscribe: () => () => {},
      getSnapshot: () => ({ connection: "open" }),
      vcsDiff: vi.fn(async () => { throw new Error("timed out"); }),
    } as unknown as HostClient;
    const root = createRoot(document.createElement("div"));
    await act(async () => { root.render(createElement(Loader, { client })); });
    await flush();
    expect(shown()?.error).toBe("timed out");
    await act(async () => { root.unmount(); });
  });

  it("reads again while the ended turn's checkpoint is still being sealed", async () => {
    vi.useFakeTimers();
    try {
      const sealed = answeredList("ready", { turns: [...(diffList(false).turns ?? []), { turn: 3, runId: "run-3", status: "ready", capturedAt: "2026-12-05T00:02:00Z" }] });
      const { client, vcsDiff } = fakeClient([answeredList("waiting_for_checkpoint", { runId: "run-3" }), sealed]);
      const root = createRoot(document.createElement("div"));
      await act(async () => { root.render(createElement(Loader, { client })); });
      await act(async () => { await vi.advanceTimersByTimeAsync(0); });
      expect(vcsDiff).toHaveBeenCalledTimes(1);
      expect(shown()?.error).toBeNull();
      await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
      expect(vcsDiff).toHaveBeenCalledTimes(2);
      expect(shown()?.turns.map((t) => t.runId)).toEqual(["run-1", "run-2", "run-3"]);
      await act(async () => { await vi.advanceTimersByTimeAsync(4000); });
      expect(vcsDiff).toHaveBeenCalledTimes(2);
      await act(async () => { root.unmount(); });
    } finally {
      vi.useRealTimers();
    }
  });
});

function RunningLoader(props: { client: HostClient; running: boolean }) {
  useThreadCheckpoints({ client: props.client, threadId: "thr-1", cwd: "/repo", enabled: true, completedRunCount: 3, rollbackEpoch: 0, running: props.running });
  return null;
}

describe("useThreadCheckpoints seal polling", () => {
  it("keeps polling after a failed read while the seal runs", async () => {
    vi.useFakeTimers();
    try {
      const sealed = answeredList("ready", { turns: [...(diffList(false).turns ?? []), { turn: 3, runId: "run-3", status: "ready", capturedAt: "2026-12-05T00:02:00Z" }] });
      const vcsDiff = vi.fn()
        .mockResolvedValueOnce(answeredList("waiting_for_checkpoint", { runId: "run-3" }))
        .mockRejectedValueOnce(new Error("timed out"))
        .mockResolvedValue(sealed);
      const client = { subscribe: () => () => {}, getSnapshot: () => ({ connection: "open" }), vcsDiff } as unknown as HostClient;
      const root = createRoot(document.createElement("div"));
      await act(async () => { root.render(createElement(RunningLoader, { client, running: false })); });
      await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
      expect(vcsDiff).toHaveBeenCalledTimes(2);
      expect(shown()?.error).toBeNull();
      await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
      expect(vcsDiff).toHaveBeenCalledTimes(3);
      expect(shown()?.turns.map((t) => t.runId)).toEqual(["run-1", "run-2", "run-3"]);
      await act(async () => { root.unmount(); });
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not poll while a turn runs and reads again when it goes idle", async () => {
    vi.useFakeTimers();
    try {
      const { client, vcsDiff } = fakeClient([answeredList("waiting_for_checkpoint", { runId: "run-3" }), diffList(false)]);
      const root = createRoot(document.createElement("div"));
      await act(async () => { root.render(createElement(RunningLoader, { client, running: true })); });
      await act(async () => { await vi.advanceTimersByTimeAsync(6000); });
      expect(vcsDiff).toHaveBeenCalledTimes(1);
      await act(async () => { root.render(createElement(RunningLoader, { client, running: false })); });
      await act(async () => { await vi.advanceTimersByTimeAsync(0); });
      expect(vcsDiff).toHaveBeenCalledTimes(2);
      await act(async () => { root.render(createElement(RunningLoader, { client, running: true })); });
      await act(async () => { await vi.advanceTimersByTimeAsync(0); });
      expect(vcsDiff).toHaveBeenCalledTimes(2);
      await act(async () => { root.unmount(); });
    } finally {
      vi.useRealTimers();
    }
  });

  it("suppresses transient timeout/unavailable errors while running and reloads automatically when idle", async () => {
    const vcsDiff = vi.fn()
      .mockRejectedValueOnce(new Error("request timed out"))
      .mockResolvedValueOnce(diffList(false));
    const client = { subscribe: () => () => {}, getSnapshot: () => ({ connection: "open" }), vcsDiff } as unknown as HostClient;
    const root = createRoot(document.createElement("div"));
    await act(async () => { root.render(createElement(RunningLoader, { client, running: true })); });
    await flush();
    expect(vcsDiff).toHaveBeenCalledTimes(1);
    expect(shown()?.error ?? null).toBeNull();
    expect(shown()?.loaded ?? false).toBe(false);

    // Same completedRunCount, only running transitions true -> false: reloads and succeeds.
    await act(async () => { root.render(createElement(RunningLoader, { client, running: false })); });
    await flush();
    expect(vcsDiff).toHaveBeenCalledTimes(2);
    expect(shown()?.error).toBeNull();
    expect(shown()?.loaded).toBe(true);
    expect(shown()?.turns.map((t) => t.runId)).toEqual(["run-1", "run-2"]);
    await act(async () => { root.unmount(); });
  });

  it("suppresses an unavailable worktree-preparing response while running and surfaces real idle failures", async () => {
    const vcsDiff = vi.fn()
      .mockResolvedValueOnce(answeredList("unavailable", { turns: [], hasUndo: undefined, restoreSafety: undefined, message: "The worktree for this thread is still being prepared." }))
      .mockRejectedValueOnce(new Error("request timed out"));
    const client = { subscribe: () => () => {}, getSnapshot: () => ({ connection: "open" }), vcsDiff } as unknown as HostClient;
    const root = createRoot(document.createElement("div"));
    await act(async () => { root.render(createElement(RunningLoader, { client, running: true })); });
    await flush();
    expect(shown()?.error ?? null).toBeNull();
    expect(shown()?.loaded ?? false).toBe(false);

    await act(async () => { root.render(createElement(RunningLoader, { client, running: false })); });
    await flush();
    expect(vcsDiff).toHaveBeenCalledTimes(2);
    expect(shown()?.error).toBe("request timed out");
    expect(shown()?.loaded).toBe(true);
    await act(async () => { root.unmount(); });
  });
});

describe("checkpoint state of many threads", () => {
  const store = () => useCheckpointRollbackStore.getState();
  const list = { turns: [], isGitRepo: true, loaded: true };
  const others = Array.from({ length: MAX_CHECKPOINT_THREADS + 5 }, (_, i) => "other-" + i);

  it("keeps the newest 32 threads and the one on screen, and never reuses a dropped counter", async () => {
    store().resetForTests();
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(createElement(Probe, { client: fakeClient([diffList(false)]).client })));
    await flush();
    store().bumpDiffEpoch("thr-1");
    store().clearUndoAvailable("thr-1", { dismissed: true });
    store().bumpDiffEpoch("other-0");
    store().bumpDiffEpoch("other-0");
    for (const id of others) {
      store().setThreadCheckpoints(id, list);
      if (id !== "other-0") store().bumpDiffEpoch(id);
      store().clearUndoAvailable(id, { dismissed: true });
    }
    const { checkpointsByThread, diffEpochByThread, dismissedUndoByThread } = store();
    for (const record of [checkpointsByThread, diffEpochByThread, dismissedUndoByThread]) {
      expect(Object.keys(record)).toHaveLength(MAX_CHECKPOINT_THREADS);
      expect(record).toHaveProperty("thr-1");
      expect(record).toHaveProperty(others.at(-1)!);
      expect(record).not.toHaveProperty("other-0");
    }
    // It had reached 2 before it was dropped.
    store().bumpDiffEpoch("other-0");
    expect(store().diffEpochByThread["other-0"]).toBe(3);
    await act(async () => root.unmount());
  });

  it("drops the lists of threads off screen on a deep pass, and keeps counters, dismissals and saved reverts", async () => {
    store().resetForTests();
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(createElement(Probe, { client: fakeClient([diffList(false)]).client })));
    await flush();
    store().setThreadCheckpoints("away", list);
    store().bumpDiffEpoch("away");
    store().clearUndoAvailable("away", { dismissed: true });
    store().setRevertedState("away", { epochs: [{}] } as never);
    noteIdleReclaimCandidate("thread-switch");
    expect(Object.keys(store().checkpointsByThread)).toEqual(["thr-1", "away"]);
    noteIdleReclaimCandidate("window-hidden");
    expect(Object.keys(store().checkpointsByThread)).toEqual(["thr-1"]);
    expect(store().diffEpochByThread).toEqual({ away: 1 });
    expect(store().dismissedUndoByThread).toEqual({ away: true });
    expect(store().revertedByThread).toHaveProperty("away");
    const shown = store().checkpointsByThread;
    noteIdleReclaimCandidate("memory-watchdog");
    expect(store().checkpointsByThread).toBe(shown);
    await act(async () => root.unmount());
    noteIdleReclaimCandidate("memory-watchdog");
    expect(store().checkpointsByThread).toEqual({});
    store().resetForTests();
  });
});
