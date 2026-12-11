import { describe, expect, it, vi } from "vite-plus/test";

import { createPullRefreshController, type PullRefreshOutcome } from "./pullRefreshController";

function fakeClock() {
  let now = 0;
  let nextId = 1;
  const timers = new Map<number, { at: number; fn: () => void }>();
  return {
    now: () => now,
    setTimeout: (fn: () => void, ms: number) => {
      const id = nextId++;
      timers.set(id, { at: now + ms, fn });
      return id;
    },
    clearTimeout: (id: unknown) => {
      timers.delete(id as number);
    },
    advance(ms: number) {
      const target = now + ms;
      for (;;) {
        const due = [...timers.entries()]
          .filter(([, timer]) => timer.at <= target)
          .sort((a, b) => a[1].at - b[1].at)[0];
        if (due === undefined) break;
        timers.delete(due[0]);
        now = due[1].at;
        due[1].fn();
      }
      now = target;
    },
    pending: () => timers.size,
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

// discipline-allow: test-fixed-sleep zero-delay macrotask turn; timers under test use the fake clock
const flush = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

function setup(run: (signal: AbortSignal) => Promise<PullRefreshOutcome>) {
  const clock = fakeClock();
  const onStart = vi.fn();
  const controller = createPullRefreshController({
    run,
    onStart,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
    now: clock.now,
  });
  const seen: boolean[] = [];
  controller.subscribe(() => seen.push(controller.getState().refreshing));
  return { clock, onStart, controller, seen };
}

describe("pull refresh controller", () => {
  it("starts idle with no outcome", () => {
    const { controller } = setup(() => Promise.resolve("live"));
    expect(controller.getState()).toEqual({ refreshing: false, lastOutcome: null });
  });

  it("shows the spinner until the run settles and reports its outcome", async () => {
    const work = deferred<PullRefreshOutcome>();
    const { clock, controller, onStart } = setup(() => work.promise);
    controller.pull();
    expect(controller.getState().refreshing).toBe(true);
    expect(onStart).toHaveBeenCalledTimes(1);
    clock.advance(2_000);
    expect(controller.getState().refreshing).toBe(true);
    work.resolve("reconnected");
    await flush();
    expect(controller.getState()).toEqual({ refreshing: false, lastOutcome: "reconnected" });
  });

  it("joins a pull made while one runs: one run, one haptic", async () => {
    const work = deferred<PullRefreshOutcome>();
    const run = vi.fn(() => work.promise);
    const { clock, controller, onStart } = setup(run);
    controller.pull();
    controller.pull();
    clock.advance(100);
    controller.pull();
    expect(run).toHaveBeenCalledTimes(1);
    expect(onStart).toHaveBeenCalledTimes(1);
    work.resolve("live");
    await flush();
    clock.advance(1_000);
    expect(controller.getState().refreshing).toBe(false);
  });

  it("keeps an instant result visible for the minimum time, so Android sees a true-to-false cycle", async () => {
    const { clock, controller, seen } = setup(() => Promise.resolve("live"));
    controller.pull();
    await flush();
    expect(controller.getState().refreshing).toBe(true);
    clock.advance(599);
    expect(controller.getState().refreshing).toBe(true);
    clock.advance(1);
    expect(controller.getState()).toEqual({ refreshing: false, lastOutcome: "live" });
    expect(seen).toEqual([true, false]);
  });

  it("joins a pull made during the minimum hold", async () => {
    const run = vi.fn(() => Promise.resolve<PullRefreshOutcome>("live"));
    const { clock, controller, onStart } = setup(run);
    controller.pull();
    await flush();
    clock.advance(300);
    controller.pull();
    expect(run).toHaveBeenCalledTimes(1);
    expect(onStart).toHaveBeenCalledTimes(1);
    clock.advance(300);
    expect(controller.getState().refreshing).toBe(false);
  });

  it("aborts a run that exceeds the maximum and ends with timeout", async () => {
    let signal: AbortSignal | null = null;
    const { clock, controller } = setup((s) => {
      signal = s;
      return new Promise<PullRefreshOutcome>(() => {});
    });
    controller.pull();
    clock.advance(9_999);
    expect(controller.getState().refreshing).toBe(true);
    expect(signal!.aborted).toBe(false);
    clock.advance(1);
    expect(signal!.aborted).toBe(true);
    expect(controller.getState()).toEqual({ refreshing: false, lastOutcome: "timeout" });
  });

  it("ignores a late answer after the maximum", async () => {
    const work = deferred<PullRefreshOutcome>();
    const { clock, controller } = setup(() => work.promise);
    controller.pull();
    clock.advance(10_000);
    work.resolve("live");
    await flush();
    expect(controller.getState()).toEqual({ refreshing: false, lastOutcome: "timeout" });
  });

  it("reports a thrown or rejected run as failed", async () => {
    const { clock, controller } = setup(() => Promise.reject(new Error("boom")));
    controller.pull();
    await flush();
    clock.advance(600);
    expect(controller.getState()).toEqual({ refreshing: false, lastOutcome: "failed" });

    const sync = setup(() => {
      throw new Error("sync boom");
    });
    sync.controller.pull();
    await flush();
    sync.clock.advance(600);
    expect(sync.controller.getState()).toEqual({ refreshing: false, lastOutcome: "failed" });
  });

  it("starts a new run once the previous one ended", async () => {
    const run = vi.fn(() => Promise.resolve<PullRefreshOutcome>("live"));
    const { clock, controller, onStart } = setup(run);
    controller.pull();
    await flush();
    clock.advance(600);
    controller.pull();
    expect(run).toHaveBeenCalledTimes(2);
    expect(onStart).toHaveBeenCalledTimes(2);
  });

  it("dispose aborts the run, clears its timers and hides the spinner", async () => {
    let signal: AbortSignal | null = null;
    const { clock, controller } = setup((s) => {
      signal = s;
      return new Promise<PullRefreshOutcome>(() => {});
    });
    controller.pull();
    controller.dispose();
    expect(signal!.aborted).toBe(true);
    expect(clock.pending()).toBe(0);
    expect(controller.getState().refreshing).toBe(false);
  });

  it("keeps the same state object between changes and stops notifying after unsubscribe", async () => {
    const clock = fakeClock();
    const controller = createPullRefreshController({
      run: () => Promise.resolve("skipped"),
      setTimeout: clock.setTimeout,
      clearTimeout: clock.clearTimeout,
      now: clock.now,
    });
    const first = controller.getState();
    expect(controller.getState()).toBe(first);
    const listener = vi.fn();
    const unsubscribe = controller.subscribe(listener);
    unsubscribe();
    controller.pull();
    await flush();
    clock.advance(600);
    expect(listener).not.toHaveBeenCalled();
    expect(controller.getState().lastOutcome).toBe("skipped");
  });
});

