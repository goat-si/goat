import { EnvironmentId } from "@goat2/contracts";
import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";

import {
  FOREGROUND_RESUME_STAGGER_MS,
  createHydrationScheduler,
  foregroundResumeDelayMs,
  isHydrationSchedulingEnabled,
  setHydrationSchedulingEnabled,
  withHydrationSlot,
} from "./hydrationScheduler.ts";

const env = (name: string) => EnvironmentId.make(name);
// Lets settled promises run their callbacks; no timer is involved.
const flush = () => new Promise<void>((resolve) => setImmediate(resolve));

function harness(viewed: EnvironmentId | null = null) {
  const yields: Array<() => void> = [];
  const timers = new Map<number, () => void>();
  let nextTimer = 0;
  let viewedId = viewed;
  const scheduler = createHydrationScheduler({
    viewedId: () => viewedId,
    yieldToHost: () => new Promise<void>((resolve) => yields.push(resolve)),
    holdLimitMs: 2_000,
    setTimeout: (callback) => {
      const id = ++nextTimer;
      timers.set(id, callback);
      return id;
    },
    clearTimeout: (id) => {
      timers.delete(id as number);
    },
  });
  const started: Array<string> = [];
  const releases = new Map<string, () => void>();
  const acquire = (name: string, lane: "viewed" | "live" | "sleeping", signal?: AbortSignal) =>
    scheduler.acquire(env(name), lane, signal).then((release) => {
      started.push(name);
      releases.set(name, release);
      return release;
    });
  const resumeHost = async () => {
    const next = yields.shift();
    expect(next).toBeDefined();
    next!();
    await flush();
  };
  const fireHoldLimits = async () => {
    const pending = [...timers.values()];
    timers.clear();
    for (const callback of pending) callback();
    await flush();
  };
  return {
    scheduler,
    started,
    releases,
    yields,
    timers,
    acquire,
    resumeHost,
    fireHoldLimits,
    setViewed: (id: EnvironmentId | null) => {
      viewedId = id;
    },
  };
}

describe("hydrationScheduler", () => {
  it("starts the viewed machine at once and the other seven one at a time with a yield first", async () => {
    const h = harness(env("e5"));
    for (const name of ["e1", "e2", "e3", "e4", "e5", "e6", "e7", "e8"]) {
      void h.acquire(name, "live");
    }
    await flush();
    expect(h.started).toEqual(["e5"]);
    expect(h.scheduler.inspect().running).toEqual([env("e5")]);
    expect(h.scheduler.inspect().queued).toEqual(
      ["e1", "e2", "e3", "e4", "e6", "e7", "e8"].map(env),
    );

    for (const name of ["e1", "e2", "e3", "e4", "e6", "e7", "e8"]) {
      expect(h.yields).toHaveLength(1);
      await h.resumeHost();
      expect(h.started.at(-1)).toBe(name);
      // One non-viewed slot: nothing else starts while it runs.
      expect(h.yields).toHaveLength(0);
      h.releases.get(name)!();
      await flush();
    }
    expect(h.started).toEqual(["e5", "e1", "e2", "e3", "e4", "e6", "e7", "e8"]);
    expect(h.scheduler.inspect()).toEqual({ running: [env("e5")], queued: [] });
  });

  it("starts live work before sleeping work and picks after the yield", async () => {
    const h = harness();
    void h.acquire("sleeping-1", "sleeping");
    void h.acquire("live-1", "live");
    void h.acquire("live-2", "live");
    await h.resumeHost();
    expect(h.started).toEqual(["live-1"]);
    h.releases.get("live-1")!();
    await h.resumeHost();
    h.releases.get("live-2")!();
    await h.resumeHost();
    expect(h.started).toEqual(["live-1", "live-2", "sleeping-1"]);
  });

  it("removes a waiter aborted while queued and rejects it as aborted", async () => {
    const h = harness();
    void h.acquire("first", "live");
    await h.resumeHost();
    const controller = new AbortController();
    const aborted = h.acquire("second", "live", controller.signal);
    void h.acquire("third", "live");
    await flush();
    controller.abort();
    await expect(aborted).rejects.toMatchObject({ name: "AbortError" });
    expect(h.scheduler.inspect().queued).toEqual([env("third")]);
    h.releases.get("first")!();
    await h.resumeHost();
    expect(h.started).toEqual(["first", "third"]);
  });

  it("rejects an already aborted signal without queueing", async () => {
    const h = harness();
    const controller = new AbortController();
    controller.abort();
    await expect(h.acquire("late", "live", controller.signal)).rejects.toMatchObject({
      name: "AbortError",
    });
    expect(h.scheduler.inspect()).toEqual({ running: [], queued: [] });
  });

  it("frees the slot after the hold limit but never lets more than two overlap", async () => {
    const h = harness();
    void h.acquire("slow-1", "live");
    void h.acquire("slow-2", "live");
    void h.acquire("next", "live");
    await h.resumeHost();
    expect(h.started).toEqual(["slow-1"]);

    await h.fireHoldLimits();
    await h.resumeHost();
    expect(h.started).toEqual(["slow-1", "slow-2"]);

    // Both held past the limit: the third waits for one of them to end.
    await h.fireHoldLimits();
    expect(h.yields).toHaveLength(0);
    expect(h.scheduler.inspect().running).toEqual([env("slow-1"), env("slow-2")]);

    h.releases.get("slow-1")!();
    await h.resumeHost();
    expect(h.started).toEqual(["slow-1", "slow-2", "next"]);
  });

  it("promotes a queued waiter to start at once", async () => {
    const h = harness();
    void h.acquire("busy", "live");
    await h.resumeHost();
    void h.acquire("other", "sleeping");
    void h.acquire("focus", "sleeping");
    await flush();
    h.setViewed(env("focus"));
    h.scheduler.promote(env("focus"));
    await flush();
    expect(h.started).toEqual(["busy", "focus"]);
    expect(h.scheduler.inspect()).toEqual({
      running: [env("busy"), env("focus")],
      queued: [env("other")],
    });
  });

  it("keeps release idempotent", async () => {
    const h = harness();
    void h.acquire("a", "live");
    void h.acquire("b", "live");
    void h.acquire("c", "live");
    await h.resumeHost();
    const release = h.releases.get("a")!;
    release();
    release();
    await h.resumeHost();
    release();
    await flush();
    expect(h.yields).toHaveLength(0);
    expect(h.started).toEqual(["a", "b"]);
    expect(h.scheduler.inspect()).toEqual({ running: [env("b")], queued: [env("c")] });
  });

  it.effect("withHydrationSlot drops the waiter when interrupted while queued", () =>
    Effect.gen(function* () {
      const h = harness();
      void h.acquire("busy", "live");
      yield* Effect.promise(() => h.resumeHost());
      const fiber = yield* withHydrationSlot(env("queued"), "live", h.scheduler)(Effect.void).pipe(
        Effect.forkChild,
      );
      yield* Effect.promise(flush);
      expect(h.scheduler.inspect().queued).toEqual([env("queued")]);
      yield* Fiber.interrupt(fiber);
      expect(h.scheduler.inspect()).toEqual({ running: [env("busy")], queued: [] });
    }),
  );

  it.effect("withHydrationSlot releases the slot when the work fails", () =>
    Effect.gen(function* () {
      const h = harness(env("viewed"));
      const exit = yield* withHydrationSlot(env("viewed"), "live", h.scheduler)(
        Effect.fail("broken"),
      ).pipe(Effect.exit);
      expect(Exit.isFailure(exit)).toBe(true);
      expect(h.scheduler.inspect()).toEqual({ running: [], queued: [] });
    }),
  );
});

describe("foregroundResumeDelayMs", () => {
  const order = ["a", "b", "c"].map(env);

  it("resumes the viewed machine at once and staggers the others in mount order", () => {
    expect(FOREGROUND_RESUME_STAGGER_MS).toBe(150);
    expect(foregroundResumeDelayMs(env("b"), env("b"), order)).toBe(0);
    expect(foregroundResumeDelayMs(env("a"), env("b"), order)).toBe(150);
    expect(foregroundResumeDelayMs(env("c"), env("b"), order)).toBe(300);
    expect(foregroundResumeDelayMs(env("c"), env("b"), order, 100)).toBe(200);
  });

  it("puts an unknown machine after every known one", () => {
    expect(foregroundResumeDelayMs(env("z"), env("b"), order)).toBe(450);
  });

  it("lets the first in line resume at once when the viewed machine has no live shell", () => {
    expect(foregroundResumeDelayMs(env("a"), null, order)).toBe(0);
    expect(foregroundResumeDelayMs(env("c"), null, order)).toBe(300);
    expect(foregroundResumeDelayMs(env("b"), env("elsewhere"), order)).toBe(150);
  });
});

describe("hydration scheduling switch", () => {
  it("is off by default, so clients that never turn it on load every shell at once", () => {
    expect(isHydrationSchedulingEnabled()).toBe(false);
    // No slot and no yield: the work runs synchronously.
    expect(Effect.runSync(withHydrationSlot(env("any"), "sleeping")(Effect.succeed(1)))).toBe(1);
  });

  it("routes the shared slot through a yield once a client turns it on", () => {
    setHydrationSchedulingEnabled(true);
    try {
      expect(() =>
        Effect.runSync(withHydrationSlot(env("not-viewed"), "sleeping")(Effect.succeed(1))),
      ).toThrow();
    } finally {
      setHydrationSchedulingEnabled(false);
    }
  });
});
