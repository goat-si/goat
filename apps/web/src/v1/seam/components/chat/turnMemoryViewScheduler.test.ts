import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostClient, HostSnapshot } from "../../../../host/client.ts";
import { createTurnMemoryViewScheduler, turnMemoryKey, type TurnMemoryKey } from "./turnMemoryViewScheduler.ts";

function fixture() {
  let snapshot = { connection: "open", state: { cards: {}, threads: {} }, outbox: [] } as unknown as HostSnapshot;
  const listeners = new Set<() => void>();
  const client = { getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); } } as unknown as HostClient;
  function setSnapshot(patch: Partial<HostSnapshot>) { snapshot = { ...snapshot, ...patch }; }
  function update(patch: Partial<HostSnapshot>) { setSnapshot(patch); listeners.forEach((fn) => fn()); }
  function thread(id: string, lines: Array<{ seq: number; type: string; runId: string }>, caughtUp = true) {
    update({ state: { ...snapshot.state, threads: { ...snapshot.state.threads, [id]: { lines, caughtUp, resetCount: 0 } } } as HostSnapshot["state"] });
  }
  return { client, setSnapshot, update, thread, listeners };
}
const key = (turnId: string, threadId = "t"): TurnMemoryKey => ({ threadId, turnId });
const flush = async () => { for (let i = 0; i < 8; i++) await Promise.resolve(); };
const pending = (threadId: string) => [{ target: { threadId }, status: "queued" }] as HostSnapshot["outbox"];
afterEach(() => vi.useRealTimers());

describe("timeline receipt scheduler", () => {
  it("refreshes a newly finished offscreen turn once, not historical replay or other threads", async () => {
    const { client, thread } = fixture();
    const finish = (seq: number, runId: string) => ({ seq, type: "run.finished", runId });
    thread("t", [finish(1, "old")]);
    const read = vi.fn(async () => ({ ok: true as const, value: null }));
    const scheduler = createTurnMemoryViewScheduler(client, read);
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
    const { client, update, thread } = fixture();
    const finish = (seq: number, runId: string) => ({ seq, type: "run.finished", runId });
    thread("t", [], false);
    let release!: () => void;
    const read = vi.fn((_client: HostClient, _key: TurnMemoryKey) => new Promise<{ ok: true; value: null }>((resolve) => { release = () => resolve({ ok: true, value: null }); }));
    const scheduler = createTurnMemoryViewScheduler(client, read);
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
    release(); await flush();
    expect(read).toHaveBeenCalledTimes(1);
    update({ outbox: [] });
    await vi.advanceTimersByTimeAsync(500); await flush();
    expect(read.mock.calls.map((call) => call[1])).toEqual([key("live"), key("live")]);
    release(); await flush();
    scheduler.endView();
  });
  it("reads only eight visible turns, newest first, serially and caches null across rerenders", async () => {
    const { client } = fixture();
    const releases: Array<() => void> = [];
    const read = vi.fn((_client: HostClient, _key: TurnMemoryKey) => new Promise<{ ok: true; value: null }>((resolve) => releases.push(() => resolve({ ok: true, value: null }))));
    const scheduler = createTurnMemoryViewScheduler(client, read);
    const turns = Array.from({ length: 30 }, (_, i) => key(String(29 - i)));
    scheduler.beginView("t");
    scheduler.updateVisible(turns.slice(0, 8));
    await flush();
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
    const { client, update } = fixture();
    const read = vi.fn(async () => ({ ok: true as const, value: null }));
    const scheduler = createTurnMemoryViewScheduler(client, read);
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
    const { client, setSnapshot, update } = fixture();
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
    const read = vi.fn(async () => ({ ok: true as const, value: null }));
    const scheduler = createTurnMemoryViewScheduler(client, read);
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

  it("ignores old results on a thread switch and retries failed reads only in a new view", async () => {
    const { client, listeners } = fixture();
    let release!: (result: { ok: true; value: null }) => void;
    const read = vi.fn((_client: HostClient, k: TurnMemoryKey) => k.turnId === "old"
      ? new Promise<{ ok: true; value: null }>((resolve) => { release = resolve; })
      : Promise.reject(new Error("unavailable")));
    const scheduler = createTurnMemoryViewScheduler(client, read);
    const changed = vi.fn();
    scheduler.subscribe(changed);
    scheduler.beginView("t"); scheduler.updateVisible([key("old")]); await flush();
    scheduler.beginView("new"); scheduler.updateVisible([key("new", "new")]); await flush();
    const calls = changed.mock.calls.length;
    release({ ok: true, value: null }); await flush();
    expect(changed).toHaveBeenCalledTimes(calls);
    expect(scheduler.getSnapshot().size).toBe(0);
    scheduler.updateVisible([key("new", "new")]); await flush();
    expect(read).toHaveBeenCalledTimes(2);
    scheduler.endView();
    expect(listeners.size).toBe(0);
    scheduler.beginView("new"); scheduler.updateVisible([key("new", "new")]); await flush();
    expect(read).toHaveBeenCalledTimes(3);
    scheduler.endView();
  });
});
