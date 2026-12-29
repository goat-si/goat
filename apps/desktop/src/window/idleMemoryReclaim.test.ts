import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  IDLE_RECLAIM,
  createIdleMemoryReclaimer,
  parseMemorySample,
  parseRendererActivity,
  type IdleReclaimOutcome,
  type RendererMemorySample,
} from "./idleMemoryReclaim.ts";

const MiB = 1024 * 1024;

/** A manual clock: timers run only when advance() reaches them, so every test is deterministic. */
function fakeClock(start = 1_000_000) {
  let current = start;
  let seq = 0;
  const timers = new Map<number, { at: number; run: () => void }>();
  const settle = () => new Promise<void>((resolve) => setImmediate(resolve));
  return {
    now: () => current,
    setTimer: (run: () => void, ms: number): unknown => {
      seq += 1;
      timers.set(seq, { at: current + ms, run });
      return seq;
    },
    clearTimer: (handle: unknown) => {
      timers.delete(handle as number);
    },
    pending: () => timers.size,
    nextAt: () => Math.min(...[...timers.values()].map((timer) => timer.at)),
    /** Moves time forward without running anything (what a slow GC does to the clock). */
    tick: (ms: number) => {
      current += ms;
    },
    async advance(ms: number): Promise<void> {
      const target = current + ms;
      for (;;) {
        const due = [...timers.entries()].filter(([, timer]) => timer.at <= target).sort((a, b) => a[1].at - b[1].at)[0];
        if (due === undefined) break;
        timers.delete(due[0]);
        current = due[1].at;
        due[1].run();
        await settle();
        await settle();
      }
      current = Math.max(current, target);
      await settle();
    },
  };
}

const sample = (over: Partial<RendererMemorySample> = {}): RendererMemorySample => ({
  heapUsedBytes: 100 * MiB,
  heapTotalBytes: 104 * MiB,
  blinkAllocatedBytes: 20 * MiB,
  webCacheReclaimableBytes: 0,
  ...over,
});

function harness(samples: RendererMemorySample[], gcMs = 100) {
  const clock = fakeClock();
  const calls: string[] = [];
  const outcomes: IdleReclaimOutcome[] = [];
  let index = 0;
  const next = () => samples[Math.min(index++, samples.length - 1)] ?? null;
  const reclaimer = createIdleMemoryReclaimer({
    clock,
    ports: {
      sample: async () => {
        calls.push("sample");
        return next();
      },
      clearWebCache: async () => {
        calls.push("clear-web-cache");
        return next();
      },
      collectGarbage: async () => {
        calls.push("gc");
        clock.tick(gcMs);
        return true;
      },
    },
    onOutcome: (outcome) => outcomes.push(outcome),
  });
  return { clock, calls, outcomes, reclaimer };
}

describe("idle memory reclaim decisions", () => {
  it("accepts only the known renderer signals and well-formed samples", () => {
    for (const kind of ["thread-switch", "panel-close", "stream-busy", "stream-idle"]) assert.equal(parseRendererActivity(kind), kind);
    for (const junk of ["window-hidden", "", null, 3, { kind: "thread-switch" }, "THREAD-SWITCH"]) assert.equal(parseRendererActivity(junk), null);
    assert.deepEqual(parseMemorySample(sample()), sample());
    assert.equal(parseMemorySample({ ...sample(), heapUsedBytes: -1 }), null);
    assert.equal(parseMemorySample({ ...sample(), heapTotalBytes: Number.POSITIVE_INFINITY }), null);
    assert.equal(parseMemorySample({ ...sample(), blinkAllocatedBytes: "1" }), null);
    assert.equal(parseMemorySample({ heapUsedBytes: 1 }), null);
    assert.equal(parseMemorySample(null), null);
  });
});

describe("idle memory reclaimer (timer-free at rest)", () => {
  it("postpones an armed timer after user input without ever arming one for input", async () => {
    const { clock, calls, reclaimer } = harness([sample()]);
    reclaimer.recordUserInput();
    assert.equal(clock.pending(), 0);
    reclaimer.candidate("thread-switch");
    const firstDeadline = clock.nextAt();
    await clock.advance(15_000);
    reclaimer.recordUserInput();
    assert.equal(clock.pending(), 1, "input keeps the one timer, it adds none");
    assert.equal(clock.nextAt(), firstDeadline, "input only marks the time; the armed timer checks it when it fires");
    await clock.advance(5_000);
    assert.deepEqual(calls, [], "input 5 s ago holds the reclaim back");
    assert.equal(clock.pending(), 1);
    assert.equal(clock.nextAt(), clock.now() + 5_000, "postponed to 10 s after the input");
    await clock.advance(5_000);
    assert.deepEqual(calls, ["sample"]);
    assert.equal(clock.pending(), 0);
  });

  it("re-arms once when a candidate arrives during a reclaim, and stops after dispose", async () => {
    let release: (() => void) | null = null;
    const clock = fakeClock();
    const reclaimer = createIdleMemoryReclaimer({
      clock,
      ports: {
        sample: () => new Promise((resolve) => (release = () => resolve(sample()))),
        clearWebCache: async () => sample(),
        collectGarbage: async () => true,
      },
    });
    reclaimer.candidate("thread-switch");
    await clock.advance(20_000);
    assert.equal(reclaimer.snapshot().running, true);
    reclaimer.candidate("thread-switch");
    assert.equal(clock.pending(), 0, "no timer while the reclaim runs");
    (release as unknown as () => void)();
    await clock.advance(0);
    assert.equal(clock.pending(), 1, "the candidate seen mid-run arms the next quiet window");
    reclaimer.dispose();
    assert.equal(clock.pending(), 0);
    reclaimer.candidate("thread-switch");
    assert.equal(clock.pending(), 0);
  });

  it("drops the GC when the person typed or switched view while the sample was out, and starts the quiet window again", async () => {
    for (const interrupt of ["input", "candidate"] as const) {
      let release: (() => void) | null = null;
      const clock = fakeClock();
      const calls: string[] = [];
      const outcomes: IdleReclaimOutcome[] = [];
      const reclaimer = createIdleMemoryReclaimer({
        clock,
        ports: {
          sample: () => new Promise((resolve) => (release = () => resolve(sample({ heapTotalBytes: 140 * MiB })))),
          clearWebCache: async () => sample(),
          collectGarbage: async () => {
            calls.push("gc");
            return true;
          },
        },
        onOutcome: (outcome) => outcomes.push(outcome),
      });
      reclaimer.candidate("thread-switch");
      await clock.advance(20_000);
      if (interrupt === "input") reclaimer.recordUserInput();
      else reclaimer.candidate("panel-close");
      (release as unknown as () => void)();
      await clock.advance(0);
      assert.deepEqual(calls, [], interrupt + " during the sample stops the GC");
      assert.deepEqual(outcomes, [{ kind: "skipped", reason: "interrupted", gates: [] }]);
      assert.equal(clock.pending(), 1, "the quiet window starts again");
      reclaimer.dispose();
    }
  });

  it("keeps the baseline and the deferral when the GC could not run, and retries after the shortest cooldown", async () => {
    const clock = fakeClock();
    const outcomes: IdleReclaimOutcome[] = [];
    const samples = [sample(), sample({ heapUsedBytes: 120 * MiB, heapTotalBytes: 124 * MiB })];
    let index = 0;
    const reclaimer = createIdleMemoryReclaimer({
      clock,
      ports: {
        sample: async () => samples[Math.min(index++, samples.length - 1)] ?? null,
        clearWebCache: async () => sample(),
        collectGarbage: async () => false,
      },
      onOutcome: (outcome) => outcomes.push(outcome),
    });
    reclaimer.candidate("thread-switch");
    await clock.advance(20_000);
    reclaimer.candidate("thread-switch");
    await clock.advance(20_000);
    const failed = outcomes.at(-1);
    assert.ok(failed?.kind === "full");
    assert.equal(failed.gcCollected, false);
    assert.equal(failed.cooldownMs, IDLE_RECLAIM.minCooldownMs);
    assert.equal(reclaimer.snapshot().baseline?.heapUsedBytes, 100 * MiB, "the growth that asked for the GC is still measured");
  });

  it("holds critical pressure back while the person types, for at most 60 s", async () => {
    const { clock, calls, reclaimer } = harness([sample()]);
    reclaimer.recordUserInput();
    const asked = clock.now();
    assert.equal(await reclaimer.pressure(), false);
    while (!calls.includes("gc") && clock.now() - asked < 120_000) {
      await clock.advance(1_000);
      reclaimer.recordUserInput();
    }
    assert.ok(calls.includes("gc"), "typing cannot starve it");
    const waited = clock.now() - asked;
    assert.ok(waited >= 59_000 && waited <= 62_000, "waited " + waited + " ms");
  });

  it("retries a pressure request whose renderer gave no sample", async () => {
    const clock = fakeClock();
    let answers = false;
    let gcs = 0;
    const reclaimer = createIdleMemoryReclaimer({
      clock,
      ports: { sample: async () => (answers ? sample() : null), clearWebCache: async () => null, collectGarbage: async () => { gcs += 1; return true; } },
    });
    assert.equal(await reclaimer.pressure(), false);
    assert.equal(gcs, 0);
    answers = true;
    await clock.advance(IDLE_RECLAIM.minCooldownMs);
    assert.equal(gcs, 1);
    reclaimer.dispose();
  });
});
