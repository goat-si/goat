import { describe, expect, it, vi } from "vitest";
import { createFinalScreenshotStore, FINAL_SCREENSHOT_TRIES_MS } from "./finalScreenshotStore.ts";

type Card = { activeRunId: string | null; machine?: { nodeId: string } };

function rig(maxBytes?: number) {
  const cards: Record<string, Card> = {};
  let stopped = false;
  const onSnapshot = new Set<() => void>();
  const onCursor = new Set<(event: unknown) => void>();
  const client = {
    getSnapshot: () => ({ state: { cards }, computerUseState: { emergencyStopped: stopped } }),
    subscribe: (listener: () => void) => (onSnapshot.add(listener), () => onSnapshot.delete(listener)),
    subscribeAgentCursor: (listener: (event: unknown) => void) => (onCursor.add(listener), () => onCursor.delete(listener)),
  };
  const timers = new Map<number, { run: () => void; delay: number }>();
  let nextTimer = 1;
  let urls = 0;
  const revoked: string[] = [];
  const answers: (Blob | null | Error)[] = [];
  const asked: string[] = [];
  const store = createFinalScreenshotStore({
    fetchPicture: async (threadId) => {
      asked.push(threadId);
      const answer = answers.shift() ?? null;
      if (answer instanceof Error) throw answer;
      return answer;
    },
    createUrl: () => `blob:${++urls}`,
    revokeUrl: (url) => void revoked.push(url),
    setTimer: (run, delay) => {
      timers.set(nextTimer, { run, delay });
      return nextTimer++;
    },
    clearTimer: (handle) => void timers.delete(handle as number),
    ...(maxBytes === undefined ? {} : { maxBytes }),
  });
  const publish = () => onSnapshot.forEach((listener) => listener());
  const tick = async () => {
    const due = [...timers];
    timers.clear();
    for (const [, timer] of due) timer.run();
    await Promise.resolve();
    await Promise.resolve();
    return due.map(([, timer]) => timer.delay);
  };
  const point = (threadId: string, targetId = "desktop-app:window:7") =>
    onCursor.forEach((listener) => listener({ threadId, snapshot: { phase: "acting", identity: { runId: cards[threadId]?.activeRunId, targetId } } }));
  const start = (threadId: string, runId: string) => {
    cards[threadId] = { ...cards[threadId], activeRunId: runId };
    publish();
  };
  const end = (threadId: string) => {
    cards[threadId] = { ...cards[threadId], activeRunId: null };
    publish();
  };
  const finish = async (threadId: string, bytes: number, runId = `run-${threadId}`) => {
    answers.push(new Blob([new Uint8Array(bytes)], { type: "image/png" }));
    start(threadId, runId);
    point(threadId);
    end(threadId);
    await tick();
  };
  const listener = vi.fn();
  const leave = store.subscribe(client as never, listener);
  return { store, cards, publish, tick, point, start, end, finish, answers, asked, revoked, listener, leave, onSnapshot, timers, stop: () => { stopped = true; publish(); } };
}

describe("final screenshots", () => {
  it("fetches the picture once a run that used a desktop app has ended", async () => {
    const r = rig();
    await r.finish("a", 10);
    expect(r.store.get("a")).toEqual({ url: "blob:1", bytes: 10 });
    expect(r.listener).toHaveBeenCalledTimes(1);
    await r.tick();
    expect(r.asked).toEqual(["a"]);
  });

  it("does not ask for browser runs, runs without a cursor or threads on another machine", async () => {
    const r = rig();
    r.start("quiet", "run-1");
    r.end("quiet");
    r.cards["far"] = { activeRunId: null, machine: { nodeId: "n1" } };
    r.start("far", "run-2");
    r.point("far");
    r.end("far");
    r.start("web", "run-3");
    r.point("web", "browser-tab:1");
    r.end("web");
    await r.tick();
    expect(r.asked).toEqual([]);
  });

  it("tries a bounded number of times and gives up on an error", async () => {
    const r = rig();
    r.start("a", "run-1");
    r.point("a");
    r.end("a");
    const delays: number[] = [];
    for (let i = 0; i < 6; i += 1) delays.push(...(await r.tick()));
    expect(delays).toEqual([...FINAL_SCREENSHOT_TRIES_MS]);
    r.answers.push(new Error("offline"));
    r.start("a", "run-2");
    r.point("a");
    r.end("a");
    await r.tick();
    expect(await r.tick()).toEqual([]);
  });

  it("keeps 16 MiB at most, dropping the oldest and releasing its URL", async () => {
    const r = rig(100);
    await r.finish("a", 40);
    await r.finish("b", 40);
    await r.finish("c", 40);
    expect([r.store.get("a"), r.store.get("b")?.bytes, r.store.get("c")?.bytes]).toEqual([null, 40, 40]);
    await r.finish("d", 101);
    expect(r.store.get("d")).toBeNull();
    expect(r.revoked).toEqual(["blob:1"]);
  });

  it("goes with the next run, a dismissal or an emergency stop", async () => {
    const r = rig();
    await r.finish("a", 10);
    r.start("a", "run-2");
    expect(r.store.get("a")).toBeNull();
    await r.finish("b", 10);
    r.store.dismiss("b");
    await r.finish("c", 10);
    r.stop();
    expect([r.store.get("b"), r.store.get("c")]).toEqual([null, null]);
    expect(r.revoked).toEqual(["blob:1", "blob:2", "blob:3"]);
  });

  it("drops an answer that arrives after the next run began", async () => {
    const r = rig();
    r.answers.push(new Blob(["x"], { type: "image/png" }));
    r.start("a", "run-1");
    r.point("a");
    r.end("a");
    const [timer] = r.timers.values();
    timer!.run();
    r.start("a", "run-2");
    await Promise.resolve();
    await Promise.resolve();
    expect(r.store.get("a")).toBeNull();
  });

  it("drops the pictures at a stop while no thread is open", async () => {
    const r = rig();
    await r.finish("a", 10);
    r.leave();
    r.stop();
    expect(r.store.get("a")).toBeNull();
    r.store.subscribe(null, () => {});
    expect(r.onSnapshot.size).toBe(1);
  });
});
