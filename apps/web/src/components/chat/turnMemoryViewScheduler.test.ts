import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../../host/client.ts";
import type { HostSnapshot } from "@goat2/client";
import { createTurnMemoryViewScheduler, turnMemoryKey, type TurnMemoryKey } from "./turnMemoryViewScheduler.ts";

type Reader = NonNullable<Parameters<typeof createTurnMemoryViewScheduler>[1]>;
const finish = (seq: number, runId: string) => ({ seq, type: "run.finished", runId });
const noReceipt = () => ({ ok: true, value: null } as const);
type EmptyReceipt = ReturnType<typeof noReceipt>;
const unavailable = (message: string) => ({ ok: false, kind: "unavailable", message } as const);

async function exhaustRetries() {
  for (const ms of [1_000, 3_000, 10_000]) {
    await vi.advanceTimersByTimeAsync(ms);
    await flush();
  }
}

function fixture() {
  let snapshot = { connection: "open", disconnectCount: 0, state: { cards: {}, threads: {} }, outbox: [] } as unknown as HostSnapshot;
  const listeners = new Set<() => void>();
  const connectionListeners = new Set<() => void>();
  const client = {
    getSnapshot: () => snapshot,
    subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); },
    subscribeConnection: (fn: () => void) => { connectionListeners.add(fn); return () => connectionListeners.delete(fn); },
  } as unknown as HostClient;
  function setSnapshot(patch: Partial<HostSnapshot>) { snapshot = { ...snapshot, ...patch }; }
  function update(patch: Partial<HostSnapshot>) { setSnapshot(patch); listeners.forEach((fn) => fn()); }
  function notifyConnection(patch: Partial<HostSnapshot>) { setSnapshot(patch); connectionListeners.forEach((fn) => fn()); }
  function thread(id: string, lines: Array<{ seq: number; type: string; runId: string }>, caughtUp = true) {
    update({ state: { ...snapshot.state, threads: { ...snapshot.state.threads, [id]: { lines, caughtUp, resetCount: 0 } } } as HostSnapshot["state"] });
  }
  const read = vi.fn<Reader>();
  const scheduler = createTurnMemoryViewScheduler(client, read);
  function beginVisible(...keys: TurnMemoryKey[]) {
    scheduler.beginView("t");
    scheduler.updateVisible(keys);
    return flush();
  }
  function reconnect() {
    update({ connection: "closed" });
    update({ connection: "open" });
  }
  return {
    client, setSnapshot, update, notifyConnection, thread, listeners, connectionListeners,
    read, scheduler, beginVisible, reconnect,
  };
}
const key = (turnId: string, threadId = "t"): TurnMemoryKey => ({ threadId, turnId });
const flush = async () => { for (let i = 0; i < 8; i++) await Promise.resolve(); };
const pending = (threadId: string) => [{ target: { threadId }, status: "queued" }] as unknown as HostSnapshot["outbox"];
afterEach(() => vi.useRealTimers());

describe("timeline receipt scheduler", () => {
  it("refreshes a newly finished offscreen turn once, not historical replay or other threads", async () => {
    const { thread, read, scheduler } = fixture();
    thread("t", [finish(1, "old")]);
    read.mockImplementation(async () => noReceipt());
    scheduler.beginView("t");
    thread("other", [finish(100, "other")]);
    thread("t", [finish(0, "older-page"), finish(1, "old"), finish(2, "new")]);
    await flush();
    expect(read.mock.calls.map((call) => call[1])).toEqual([key("new")]);
    thread("t", [finish(0, "older-page"), finish(1, "old"), finish(2, "new")]);
    scheduler.updateVisible([key("new")]);
    await flush();
    expect(read).toHaveBeenCalledTimes(1);
    scheduler.endView();
  });

  it("baselines replay and refreshes an in-flight turn after a live finish, behind sends", async () => {
    vi.useFakeTimers();
    const { update, thread, read, scheduler } = fixture();
    thread("t", [], false);
    let release!: () => void;
    read.mockImplementation(() => new Promise<EmptyReceipt>((resolve) => {
      release = () => resolve(noReceipt());
    }));
    scheduler.beginView("t");
    thread("t", [finish(1, "history")], false);
    thread("t", [finish(1, "history")], true);
    await flush();
    expect(read).not.toHaveBeenCalled();
    scheduler.updateVisible([key("live")]);
    await flush();
    update({ outbox: pending("t") });
    thread("t", [finish(1, "history"), finish(2, "live")]);
    scheduler.updateVisible([]);
    release();
    await flush();
    expect(read).toHaveBeenCalledTimes(1);
    update({ outbox: [] });
    await vi.advanceTimersByTimeAsync(500);
    await flush();
    expect(read.mock.calls.map((call) => call[1])).toEqual([key("live"), key("live")]);
    release();
    await flush();
    scheduler.endView();
  });

  it("reads only eight visible turns, newest first, serially and caches null across rerenders", async () => {
    const { read, scheduler, beginVisible } = fixture();
    const releases: Array<() => void> = [];
    read.mockImplementation(() => new Promise<EmptyReceipt>((resolve) => releases.push(() => resolve(noReceipt()))));
    const turns = Array.from({ length: 30 }, (_, i) => key(String(29 - i)));
    await beginVisible(...turns.slice(0, 8));
    for (let i = 0; i < 8; i++) {
      expect(read.mock.calls.map((call) => call[1])).toEqual(turns.slice(0, i + 1));
      releases[i]!();
      await flush();
    }
    scheduler.updateVisible(turns.slice(0, 8));
    await flush();
    expect(read).toHaveBeenCalledTimes(8);
    expect(scheduler.getSnapshot().has(turnMemoryKey(turns[0]!))).toBe(true);
    expect(scheduler.getSnapshot().get(turnMemoryKey(turns[0]!))).toBeNull();
    scheduler.endView();
  });

  it("pauses for same-thread sends and resumes 500ms after enqueue without blocking other threads", async () => {
    vi.useFakeTimers();
    const { update, read, scheduler } = fixture();
    read.mockImplementation(async () => noReceipt());
    scheduler.beginView("t");
    update({ outbox: pending("t") });
    scheduler.updateVisible([key("a"), key("b", "other")]);
    await flush();
    expect(read).toHaveBeenCalledTimes(1);
    expect(read.mock.calls[0]![1]).toEqual(key("b", "other"));
    update({ outbox: [] });
    await vi.advanceTimersByTimeAsync(499);
    expect(read).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    await flush();
    expect(read).toHaveBeenCalledTimes(2);
    scheduler.endView();
  });

  it("backs off when a send appears before the delayed subscriber notification", async () => {
    vi.useFakeTimers();
    const { client, setSnapshot, update, read, scheduler } = fixture();
    const getSnapshot = client.getSnapshot.bind(client);
    let snapshotReads = 0;
    let overflow = false;
    client.getSnapshot = () => {
      if (++snapshotReads > 20) {
        overflow = true;
        setSnapshot({ outbox: [] }); // Bound the old microtask loop so the test can finish.
      }
      return getSnapshot();
    };
    read.mockImplementation(async () => noReceipt());
    scheduler.beginView("t");
    scheduler.updateVisible([key("a"), key("b", "other")]);
    setSnapshot({ outbox: pending("t") });
    for (let i = 0; i < 100; i++) await Promise.resolve();
    expect(overflow).toBe(false);
    expect(read.mock.calls.map((call) => call[1])).toEqual([key("b", "other")]);
    update({ outbox: pending("t") });
    update({ outbox: [] });
    await vi.advanceTimersByTimeAsync(499);
    expect(read).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    await flush();
    expect(read.mock.calls.map((call) => call[1])).toEqual([key("b", "other"), key("a")]);
    scheduler.endView();
  });

  it("ignores old results on a thread switch and avoids redundant retries while backed off", async () => {
    vi.useFakeTimers();
    const { listeners, read, scheduler, beginVisible } = fixture();
    let release!: (result: EmptyReceipt) => void;
    read.mockImplementation((_client, k) => k.turnId === "old"
      ? new Promise<EmptyReceipt>((resolve) => { release = resolve; })
      : Promise.reject(new Error("unavailable")));
    const changed = vi.fn();
    scheduler.subscribe(changed);
    await beginVisible(key("old"));
    scheduler.beginView("new");
    scheduler.updateVisible([key("new", "new")]);
    await flush();
    const calls = changed.mock.calls.length;
    release(noReceipt());
    await flush();
    expect(changed).toHaveBeenCalledTimes(calls);
    expect(scheduler.getSnapshot().size).toBe(0);
    // Repeated updateVisible with the same already-visible key does not storm while backed off.
    scheduler.updateVisible([key("new", "new")]);
    await flush();
    expect(read).toHaveBeenCalledTimes(2);
    scheduler.endView();
    expect(listeners.size).toBe(0);
    scheduler.beginView("new");
    scheduler.updateVisible([key("new", "new")]);
    await flush();
    expect(read).toHaveBeenCalledTimes(3);
    scheduler.endView();
  });

  it("retries failed ok:false responses with bounded backoff and populates results on recovery", async () => {
    vi.useFakeTimers();
    const { read, scheduler, beginVisible } = fixture();
    const receipt = {
      threadId: "t",
      turnId: "r1",
      entries: [],
      recalledIds: [],
      writtenIds: [],
      truncated: false,
      incomplete: false,
      updatedAt: "2026-12-03T00:00:00Z",
    };
    read
      .mockResolvedValueOnce(unavailable("offline"))
      .mockResolvedValueOnce({ ok: true as const, value: receipt });
    const changed = vi.fn();
    scheduler.subscribe(changed);
    await beginVisible(key("r1"));
    expect(read).toHaveBeenCalledTimes(1);
    expect(scheduler.getSnapshot().has(turnMemoryKey(key("r1")))).toBe(false);

    // Must not spin in a tight microtask loop before backoff elapses.
    await vi.advanceTimersByTimeAsync(999);
    await flush();
    expect(read).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(1);
    await flush();
    expect(read).toHaveBeenCalledTimes(2);
    expect(scheduler.getSnapshot().get(turnMemoryKey(key("r1")))).toEqual(receipt);
    expect(changed).toHaveBeenCalled();
    scheduler.endView();
  });

  it("retries failed reads immediately upon host reconnect even after automatic backoff exhaustion", async () => {
    vi.useFakeTimers();
    const { read, scheduler, beginVisible, reconnect } = fixture();
    read.mockRejectedValueOnce(new Error("down-1"));
    for (const message of ["down-2", "down-3", "down-4"]) {
      read.mockResolvedValueOnce({ ok: false, kind: "failed", message });
    }
    read.mockResolvedValueOnce(noReceipt());
    await beginVisible(key("r1"));
    expect(read).toHaveBeenCalledTimes(1);

    // Exhaust bounded automatic retries (1s, 3s, 10s).
    await exhaustRetries();
    expect(read).toHaveBeenCalledTimes(4);

    // Stays quiet after exhaustion until a recovery event.
    await vi.advanceTimersByTimeAsync(60_000);
    await flush();
    expect(read).toHaveBeenCalledTimes(4);

    // Disconnect and reconnect must clear failure suppression and retry immediately.
    reconnect();
    await flush();
    expect(read).toHaveBeenCalledTimes(5);
    expect(scheduler.getSnapshot().get(turnMemoryKey(key("r1")))).toBeNull();
    scheduler.endView();
  });

  it("retries a failed visible turn when it leaves and re-enters visibility without reopening the view", async () => {
    vi.useFakeTimers();
    const { read, scheduler, beginVisible } = fixture();
    read
      .mockResolvedValueOnce(unavailable("busy"))
      .mockResolvedValueOnce(noReceipt());
    await beginVisible(key("r1"));
    expect(read).toHaveBeenCalledTimes(1);

    // Scroll out and scroll back in.
    scheduler.updateVisible([]);
    scheduler.updateVisible([key("r1")]);
    await flush();
    expect(read).toHaveBeenCalledTimes(2);
    expect(scheduler.getSnapshot().get(turnMemoryKey(key("r1")))).toBeNull();
    scheduler.endView();
  });

  it("retries a failed run.finished refresh on reconnect so fresh turn receipts are not dropped", async () => {
    vi.useFakeTimers();
    const { thread, read, scheduler, reconnect } = fixture();
    thread("t", [finish(1, "old")]);
    read
      .mockResolvedValueOnce(unavailable("offline"))
      .mockResolvedValueOnce(noReceipt());
    scheduler.beginView("t");
    thread("t", [finish(1, "old"), finish(2, "fresh")]);
    await flush();
    expect(read).toHaveBeenCalledTimes(1);
    expect(scheduler.getSnapshot().has(turnMemoryKey(key("fresh")))).toBe(false);

    reconnect();
    await flush();
    expect(read).toHaveBeenCalledTimes(2);
    expect(scheduler.getSnapshot().get(turnMemoryKey(key("fresh")))).toBeNull();
    scheduler.endView();
  });

  it("does not starve sibling visible turns when one turn fails", async () => {
    vi.useFakeTimers();
    const { read, scheduler, beginVisible } = fixture();
    read
      .mockResolvedValueOnce(unavailable("transient"))
      .mockResolvedValueOnce(noReceipt())
      .mockResolvedValueOnce(noReceipt());
    await beginVisible(key("r1"), key("r2"));
    await flush();
    // r1 failed and entered backoff; r2 still read immediately without waiting for r1.
    expect(read.mock.calls.map((call) => call[1])).toEqual([key("r1"), key("r2")]);
    expect(scheduler.getSnapshot().has(turnMemoryKey(key("r1")))).toBe(false);
    expect(scheduler.getSnapshot().get(turnMemoryKey(key("r2")))).toBeNull();

    await vi.advanceTimersByTimeAsync(1_000);
    await flush();
    expect(read).toHaveBeenCalledTimes(3);
    expect(scheduler.getSnapshot().get(turnMemoryKey(key("r1")))).toBeNull();
    scheduler.endView();
  });

  it("fences same-thread reopen against stale in-flight reads and clears all timers on endView", async () => {
    vi.useFakeTimers();
    const { read, scheduler, beginVisible } = fixture();
    const releases: Array<(result: EmptyReceipt) => void> = [];
    read.mockImplementation(() => new Promise<EmptyReceipt>((resolve) => releases.push(resolve)));
    await beginVisible(key("r1"));
    expect(read).toHaveBeenCalledTimes(1);

    // Reopen the SAME thread while the previous view's read is still pending.
    await beginVisible(key("r1"), key("r2"));
    expect(read).toHaveBeenCalledTimes(2);

    // Settling the stale first read must neither populate results nor break serialization for the new view.
    releases[0]!(noReceipt());
    await flush();
    expect(read).toHaveBeenCalledTimes(2);
    expect(scheduler.getSnapshot().size).toBe(0);

    // Settling the new view's r1 advances to r2 cleanly.
    releases[1]!(noReceipt());
    await flush();
    expect(read).toHaveBeenCalledTimes(3);
    expect(scheduler.getSnapshot().has(turnMemoryKey(key("r1")))).toBe(true);
    releases[2]!(noReceipt());
    await flush();
    expect(scheduler.getSnapshot().has(turnMemoryKey(key("r2")))).toBe(true);

    scheduler.endView();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("does not arm a backoff timer when a failing non-refresh turn has already scrolled out of view", async () => {
    vi.useFakeTimers();
    const { read, scheduler, beginVisible } = fixture();
    let rejectRead!: (err: Error) => void;
    read.mockImplementation(() => new Promise<EmptyReceipt>((_resolve, reject) => {
      rejectRead = reject;
    }));
    await beginVisible(key("r1"));
    expect(read).toHaveBeenCalledTimes(1);

    // Scroll out before the in-flight read rejects.
    scheduler.updateVisible([]);
    rejectRead(new Error("transient"));
    await flush();
    expect(vi.getTimerCount()).toBe(0);
    scheduler.endView();
  });

  it("retries exhausted reads after an rAF-coalesced reconnect via subscribeConnection and disconnectCount", async () => {
    vi.useFakeTimers();
    const { update, notifyConnection, connectionListeners, read, scheduler, beginVisible } = fixture();
    for (let attempt = 1; attempt <= 8; attempt++) {
      read.mockResolvedValueOnce(unavailable(`fail-${attempt}`));
    }
    read.mockResolvedValueOnce(noReceipt());
    await beginVisible(key("r1"));
    await exhaustRetries();
    expect(read).toHaveBeenCalledTimes(4);

    // Case A: rAF-coalesced reconnect where subscribe only sees connection:"open" with disconnectCount incremented.
    update({ connection: "open", disconnectCount: 1 });
    await flush();
    expect(read).toHaveBeenCalledTimes(5);

    // Exhaust retries again.
    await exhaustRetries();
    expect(read).toHaveBeenCalledTimes(8);

    // Case B: synchronous subscribeConnection edge closed -> open before any rAF subscribe wake.
    notifyConnection({ connection: "closed", disconnectCount: 2 });
    notifyConnection({ connection: "open", disconnectCount: 2 });
    await flush();
    expect(read).toHaveBeenCalledTimes(9);
    expect(scheduler.getSnapshot().get(turnMemoryKey(key("r1")))).toBeNull();

    scheduler.endView();
    expect(connectionListeners.size).toBe(0);
  });
});
