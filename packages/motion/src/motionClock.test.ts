import { describe, expect, it } from "vitest";
import { MOTION_TOKENS, createMotionClock, type MotionFrameScheduler } from "./index.ts";

/** Deterministic timers plus a display frame source that only runs when the test steps a frame. */
function createFakeFrames(initialNow = 0) {
  let nowMs = initialNow;
  let nextId = 1;
  const timers = new Map<number, { readonly dueAt: number; readonly fn: () => void }>();
  const frames = new Map<number, (timeMs: number) => void>();
  let frameRequests = 0;

  const scheduler: MotionFrameScheduler = {
    now: () => nowMs,
    setTimeout: (fn, delayMs) => {
      const id = nextId++;
      timers.set(id, { dueAt: nowMs + Math.max(0, delayMs), fn });
      return id;
    },
    clearTimeout: (handle) => {
      if (typeof handle === "number") timers.delete(handle);
    },
    requestFrame: (callback) => {
      frameRequests += 1;
      const id = nextId++;
      frames.set(id, callback);
      return id;
    },
    cancelFrame: (handle) => {
      if (typeof handle === "number") frames.delete(handle);
    },
  };

  const advance = (ms: number) => {
    const target = nowMs + ms;
    for (;;) {
      let earliest: [number, { readonly dueAt: number; readonly fn: () => void }] | undefined;
      for (const entry of timers) {
        if (entry[1].dueAt <= target && (earliest === undefined || entry[1].dueAt < earliest[1].dueAt)) earliest = entry;
      }
      if (earliest === undefined) break;
      timers.delete(earliest[0]);
      nowMs = earliest[1].dueAt;
      earliest[1].fn();
    }
    nowMs = target;
  };

  /** One 16 ms display frame: timers due in it fire, then the frame callbacks pending at its start run. */
  const frame = () => {
    advance(16);
    const due = [...frames.values()];
    frames.clear();
    for (const callback of due) callback(nowMs);
  };

  return { scheduler, frame, advance, pendingFrames: () => frames.size, frameRequests: () => frameRequests };
}

describe("createMotionClock", () => {
  it("runs every scheduled task in one shared frame request and then asks for none", () => {
    const fake = createFakeFrames();
    const clock = createMotionClock({ scheduler: fake.scheduler });
    const ran: string[] = [];
    const phaseSync = () => ran.push("phase");
    clock.schedule(phaseSync);
    clock.schedule(phaseSync);
    clock.schedule(() => ran.push("other"));
    expect(fake.frameRequests()).toBe(1);

    fake.frame();
    expect(ran).toEqual(["phase", "other"]);
    expect(fake.pendingFrames()).toBe(0);
    fake.advance(10_000);
    expect(fake.frameRequests()).toBe(1);
    clock.dispose();
  });

  it("measures time from startTime 0 of the scheduler's clock", () => {
    const fake = createFakeFrames(2_500);
    const clock = createMotionClock({ scheduler: fake.scheduler });
    expect(clock.startTime).toBe(0);
    expect(clock.now()).toBe(2_500);
    clock.dispose();
  });

  it("rests after 20s without deltas, holds work without frames while resting, and wakes on a delta", () => {
    const fake = createFakeFrames();
    const clock = createMotionClock({ scheduler: fake.scheduler });
    fake.advance(MOTION_TOKENS.governance.idleFreezeMs - 1);
    expect(clock.getSnapshot().state).toBe("active");
    fake.advance(1);
    expect(clock.getSnapshot().state).toBe("resting");

    const ran: number[] = [];
    clock.schedule((time) => ran.push(time));
    fake.advance(60_000);
    expect(fake.frameRequests()).toBe(0);
    expect(ran).toEqual([]);

    clock.markDelta();
    expect(clock.getSnapshot().state).toBe("active");
    expect(fake.pendingFrames()).toBe(1);
    fake.frame();
    expect(ran).toHaveLength(1);
    clock.dispose();
  });

  it("stays active while deltas keep arriving", () => {
    const fake = createFakeFrames();
    const clock = createMotionClock({ scheduler: fake.scheduler });
    for (let i = 0; i < 6; i += 1) {
      fake.advance(15_000);
      clock.markDelta();
    }
    expect(clock.getSnapshot().state).toBe("active");
    fake.advance(MOTION_TOKENS.governance.idleFreezeMs);
    expect(clock.getSnapshot().state).toBe("resting");
    clock.dispose();
  });

  it("never wakes a hidden page or reduced motion and requests no frames there", () => {
    const fake = createFakeFrames();
    const clock = createMotionClock({ scheduler: fake.scheduler, pageVisible: false });
    const ran: number[] = [];
    clock.schedule((time) => ran.push(time));
    clock.markDelta();
    clock.markActivity();
    expect(clock.getSnapshot().state).toBe("paused");
    expect(fake.frameRequests()).toBe(0);

    clock.setPageVisible(true);
    expect(fake.pendingFrames()).toBe(1);
    fake.frame();
    expect(ran).toHaveLength(1);

    clock.setReducedMotion(true);
    clock.schedule((time) => ran.push(time));
    clock.markDelta();
    fake.advance(30_000);
    expect(clock.getSnapshot().state).toBe("paused");
    expect(fake.frameRequests()).toBe(1);
    clock.dispose();
  });

  it("cancels a pending frame on dispose", () => {
    const fake = createFakeFrames();
    const clock = createMotionClock({ scheduler: fake.scheduler });
    const ran: number[] = [];
    clock.schedule((time) => ran.push(time));
    clock.dispose();
    expect(fake.pendingFrames()).toBe(0);
    fake.frame();
    expect(ran).toEqual([]);
  });
});
