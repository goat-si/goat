import { describe, expect, it } from "vitest";
import {
  MOTION_TOKENS,
  createIdleMotionGovernor,
  createStreamingTextReveal,
  createWorkShimmerArbiter,
  type MotionTimerScheduler,
} from "./index.ts";

function createFakeScheduler(initialNow = 0) {
  let nowMs = initialNow;
  let nextId = 1;
  const timers = new Map<number, { readonly dueAt: number; readonly fn: () => void }>();

  const scheduler: MotionTimerScheduler = {
    now: () => nowMs,
    setTimeout: (fn, delayMs) => {
      const id = nextId++;
      timers.set(id, { dueAt: nowMs + Math.max(0, delayMs), fn });
      return id;
    },
    clearTimeout: (handle) => {
      if (typeof handle === "number") timers.delete(handle);
    },
  };

  function advanceBy(ms: number) {
    const target = nowMs + ms;
    while (true) {
      let earliestId: number | null = null;
      let earliestDue = Infinity;
      for (const [id, entry] of timers) {
        if (entry.dueAt <= target && entry.dueAt < earliestDue) {
          earliestDue = entry.dueAt;
          earliestId = id;
        }
      }
      if (earliestId === null) break;
      const next = timers.get(earliestId);
      timers.delete(earliestId);
      nowMs = earliestDue;
      next?.fn();
    }
    nowMs = target;
  }

  return {
    scheduler,
    advanceBy,
    pendingCount: () => timers.size,
  };
}

describe("createIdleMotionGovernor", () => {
  it("pauses immediately on hidden page or reduced motion and refuses to wake while gated", () => {
    const fake = createFakeScheduler(0);
    const governor = createIdleMotionGovernor({
      scheduler: fake.scheduler,
      pageVisible: true,
      reducedMotion: false,
    });

    governor.setReducedMotion(true);
    expect(governor.getSnapshot().state).toBe("paused");
    expect(governor.getSnapshot().paused).toBe(true);
    expect(governor.getSnapshot().resting).toBe(false);
    expect(fake.pendingCount()).toBe(0);

    governor.markActivity();
    expect(governor.getSnapshot().state).toBe("paused");

    governor.setReducedMotion(false);
    expect(governor.getSnapshot().state).toBe("active");
    expect(fake.pendingCount()).toBe(1);

    governor.setPageVisible(false);
    expect(governor.getSnapshot().state).toBe("paused");
    expect(fake.pendingCount()).toBe(0);

    governor.setPageVisible(true);
    expect(governor.getSnapshot().state).toBe("active");
    fake.advanceBy(MOTION_TOKENS.governance.idleFreezeMs);
    expect(governor.getSnapshot().state).toBe("resting");

    governor.dispose();
  });
});

describe("createWorkShimmerArbiter", () => {
  it("grants at most one owner by highest rank and breaks ties by newest claim", () => {
    const arbiter = createWorkShimmerArbiter();
    let notifications = 0;
    const unsubscribe = arbiter.subscribe(() => {
      notifications += 1;
    });

    expect(arbiter.owner()).toBeNull();
    arbiter.claim(1, 0);
    expect(arbiter.owner()).toBe(1);

    arbiter.claim(2, 2);
    expect(arbiter.owner()).toBe(2);

    // Lower rank claim does not steal ownership or notify listeners.
    const countBefore = notifications;
    arbiter.claim(3, 1);
    expect(arbiter.owner()).toBe(2);
    expect(notifications).toBe(countBefore);

    // Same rank tie goes to newest claim.
    arbiter.claim(4, 2);
    expect(arbiter.owner()).toBe(4);

    arbiter.release(4);
    expect(arbiter.owner()).toBe(2);

    arbiter.release(2);
    expect(arbiter.owner()).toBe(3);

    unsubscribe();
    arbiter.release(3);
    arbiter.release(1);
    expect(arbiter.owner()).toBeNull();
  });
});

describe("streaming text reveal", () => {
  it("preserves active selection range without prematurely collapsing word boundaries", () => {
    const reveal = createStreamingTextReveal({ wordFadeWindowMs: 350 });
    reveal.push("Alpha beta ", 100);
    reveal.push("Alpha beta gamma delta", 200);

    // User selects "gamma" [11..16]; advancing past 350ms must keep fadeFrom <= 11 while held.
    reveal.setHoldRange({ start: 11, end: 16 });
    const held = reveal.snapshot("Alpha beta gamma delta", 1_000, false);
    expect(held.fadeFrom).toBeLessThanOrEqual(11);
    expect(held.segments.some((s) => s.kind === "word" && s.text.includes("gamma"))).toBe(true);

    // Releasing hold lets fadeFrom settle to the full text.
    reveal.setHoldRange(null);
    const settled = reveal.snapshot("Alpha beta gamma delta", 1_000, false);
    expect(settled.segments).toEqual([{ kind: "plain", offset: 0, text: "Alpha beta gamma delta" }]);
  });

  it("degrades to drawsWhole after 3 consecutive slow steps or under reduced motion", () => {
    const reveal = createStreamingTextReveal({ slowFrameBudgetMs: 16, slowFrameStreakLimit: 3 });
    reveal.push("First chunk", 0);
    reveal.recordStepDuration(20);
    reveal.recordStepDuration(10); // resets streak
    reveal.recordStepDuration(22);
    reveal.recordStepDuration(25);
    expect(reveal.isDegraded()).toBe(false);

    reveal.recordStepDuration(19);
    expect(reveal.isDegraded()).toBe(true);
    expect(reveal.snapshot("First chunk more", 10, false).segments).toEqual([
      { kind: "plain", offset: 0, text: "First chunk more" },
    ]);

    const fresh = createStreamingTextReveal();
    fresh.push("Instant text", 0);
    expect(fresh.snapshot("Instant text", 0, true).segments).toEqual([
      { kind: "plain", offset: 0, text: "Instant text" },
    ]);
  });
});
