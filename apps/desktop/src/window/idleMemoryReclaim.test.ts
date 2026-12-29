import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  IDLE_RECLAIM,
  createIdleMemoryReclaimer,
  decideReclaim,
  idleReclaimEnabled,
  parseMemorySample,
  parseRendererActivity,
  ratchetBaseline,
  reclaimCooldownMs,
  reclaimGates,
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
  it("scales the cooldown with the reclaim's duration between 30 s and 5 min", () => {
    assert.equal(reclaimCooldownMs(0), 30_000);
    assert.equal(reclaimCooldownMs(59), 30_000);
    assert.equal(reclaimCooldownMs(60), 30_000);
    assert.equal(reclaimCooldownMs(100), 50_000);
    assert.equal(reclaimCooldownMs(123.4), 61_700);
    assert.equal(reclaimCooldownMs(600), 300_000);
    assert.equal(reclaimCooldownMs(5_000), 300_000);
    assert.equal(reclaimCooldownMs(Number.NaN), 30_000);
    assert.equal(reclaimCooldownMs(-5), 30_000);
  });

  it("opens each of the four gates exactly at its threshold", () => {
    const baseline = { heapUsedBytes: 100 * MiB, blinkAllocatedBytes: 20 * MiB };
    assert.deepEqual(reclaimGates(sample(), baseline), []);
    // Unused JS heap: total - used.
    assert.deepEqual(reclaimGates(sample({ heapTotalBytes: 100 * MiB + 12 * MiB - 1 }), baseline), []);
    assert.deepEqual(reclaimGates(sample({ heapTotalBytes: 112 * MiB }), baseline), ["unused-heap"]);
    // JS heap growth over the baseline.
    assert.deepEqual(reclaimGates(sample({ heapUsedBytes: 116 * MiB - 1, heapTotalBytes: 120 * MiB }), baseline), []);
    assert.deepEqual(reclaimGates(sample({ heapUsedBytes: 116 * MiB, heapTotalBytes: 120 * MiB }), baseline), ["heap-growth"]);
    // Blink (Oilpan / PartitionAlloc) growth over the baseline.
    assert.deepEqual(reclaimGates(sample({ blinkAllocatedBytes: 24 * MiB - 1 }), baseline), []);
    assert.deepEqual(reclaimGates(sample({ blinkAllocatedBytes: 24 * MiB }), baseline), ["blink-growth"]);
    // Reclaimable WebCache.
    assert.deepEqual(reclaimGates(sample({ webCacheReclaimableBytes: 4 * MiB - 1 }), baseline), []);
    assert.deepEqual(reclaimGates(sample({ webCacheReclaimableBytes: 4 * MiB }), baseline), ["web-cache"]);
    assert.equal(IDLE_RECLAIM.unusedHeapBytes, 12 * MiB);
    assert.equal(IDLE_RECLAIM.heapGrowthBytes, 16 * MiB);
    assert.equal(IDLE_RECLAIM.blinkGrowthBytes, 4 * MiB);
    assert.equal(IDLE_RECLAIM.webCacheBytes, 4 * MiB);
  });

  it("reclaims fully on a heap gate, clears only the WebCache on its own gate, and defers GC while hidden and streaming", () => {
    const baseline = { heapUsedBytes: 100 * MiB, blinkAllocatedBytes: 20 * MiB };
    const heavy = sample({ heapTotalBytes: 130 * MiB, webCacheReclaimableBytes: 8 * MiB });
    assert.deepEqual(decideReclaim(heavy, baseline, { hidden: false, busy: false }), {
      action: "full",
      gates: ["unused-heap", "web-cache"],
      deferFull: false,
    });
    assert.deepEqual(decideReclaim(heavy, baseline, { hidden: false, busy: true }).action, "full");
    assert.deepEqual(decideReclaim(heavy, baseline, { hidden: true, busy: true }), {
      action: "web-cache",
      gates: ["unused-heap", "web-cache"],
      deferFull: true,
    });
    assert.deepEqual(decideReclaim(sample({ heapTotalBytes: 130 * MiB }), baseline, { hidden: true, busy: true }), {
      action: "none",
      gates: ["unused-heap"],
      deferFull: true,
    });
    assert.deepEqual(decideReclaim(sample({ webCacheReclaimableBytes: 8 * MiB }), baseline, { hidden: false, busy: false }), {
      action: "web-cache",
      gates: ["web-cache"],
      deferFull: false,
    });
    assert.equal(decideReclaim(sample(), baseline, { hidden: true, busy: false }).action, "none");

    // Bounded heap-growth fallback: even while hidden and busy, exceeding maxDeferredHeapGrowthBytes or
    // maxDeferredHeapUsedBytes overrides deferral so the renderer cannot balloon unboundedly.
    const overgrown = sample({
      heapUsedBytes: baseline.heapUsedBytes + IDLE_RECLAIM.maxDeferredHeapGrowthBytes,
      heapTotalBytes: baseline.heapUsedBytes + IDLE_RECLAIM.maxDeferredHeapGrowthBytes + 16 * MiB,
    });
    assert.deepEqual(decideReclaim(overgrown, baseline, { hidden: true, busy: true }), {
      action: "full",
      gates: ["unused-heap", "heap-growth"],
      deferFull: false,
    });

    const highBaseline = { heapUsedBytes: 490 * MiB, blinkAllocatedBytes: 20 * MiB };
    const absoluteCeiling = sample({
      heapUsedBytes: IDLE_RECLAIM.maxDeferredHeapUsedBytes,
      heapTotalBytes: IDLE_RECLAIM.maxDeferredHeapUsedBytes + 16 * MiB,
    });
    assert.deepEqual(decideReclaim(absoluteCeiling, highBaseline, { hidden: true, busy: true }), {
      action: "full",
      gates: ["unused-heap", "heap-growth"],
      deferFull: false,
    });
  });

  it("ratchets the baseline down when the heap shrank on its own, never up", () => {
    const first = ratchetBaseline(null, sample());
    assert.deepEqual(first, { heapUsedBytes: 100 * MiB, blinkAllocatedBytes: 20 * MiB });
    assert.deepEqual(ratchetBaseline(first, sample({ heapUsedBytes: 80 * MiB, blinkAllocatedBytes: 25 * MiB })), {
      heapUsedBytes: 80 * MiB,
      blinkAllocatedBytes: 20 * MiB,
    });
    assert.deepEqual(ratchetBaseline(first, sample({ heapUsedBytes: 140 * MiB, blinkAllocatedBytes: 18 * MiB })), {
      heapUsedBytes: 100 * MiB,
      blinkAllocatedBytes: 18 * MiB,
    });
  });

  it("is on unless GOAT2_RENDERER_IDLE_RECLAIM=0", () => {
    assert.equal(idleReclaimEnabled({}), true);
    assert.equal(idleReclaimEnabled({ GOAT2_RENDERER_IDLE_RECLAIM: "1" }), true);
    assert.equal(idleReclaimEnabled({ GOAT2_RENDERER_IDLE_RECLAIM: "0" }), false);
    assert.equal(idleReclaimEnabled({ GOAT2_RENDERER_IDLE_RECLAIM: " 0 " }), false);
  });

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
  it("holds no timer at rest: visibility, busy state and input never arm one", async () => {
    const { clock, calls, reclaimer } = harness([sample()]);
    assert.equal(clock.pending(), 0);
    reclaimer.setHidden(true);
    reclaimer.setHidden(false);
    reclaimer.activity("stream-busy");
    reclaimer.recordUserInput();
    reclaimer.recordUserInput();
    assert.equal(clock.pending(), 0);
    assert.equal(reclaimer.armedTimerCount(), 0);
    await clock.advance(10 * 60_000);
    assert.deepEqual(calls, []);
  });

  it("arms one one-shot timer per quiet window, restarted by later candidates", async () => {
    const { clock, calls, reclaimer } = harness([sample()]);
    reclaimer.candidate("thread-switch");
    assert.equal(clock.pending(), 1);
    assert.equal(clock.nextAt(), clock.now() + IDLE_RECLAIM.visibleQuietMs);
    await clock.advance(15_000);
    reclaimer.activity("panel-close");
    assert.equal(clock.pending(), 1, "a second candidate restarts the one timer");
    assert.equal(clock.nextAt(), clock.now() + 20_000);
    await clock.advance(19_999);
    assert.deepEqual(calls, []);
    await clock.advance(1);
    assert.deepEqual(calls, ["sample"]);
    assert.equal(clock.pending(), 0, "nothing is left armed after the check");
  });

  it("waits 30 s after the window hid and 20 s after it lost focus", () => {
    const hidden = harness([sample()]);
    hidden.reclaimer.candidate("window-hidden");
    assert.equal(hidden.clock.nextAt(), hidden.clock.now() + 30_000);
    const blurred = harness([sample()]);
    blurred.reclaimer.candidate("window-blur");
    assert.equal(blurred.clock.nextAt(), blurred.clock.now() + 20_000);
  });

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

  it("clears only the WebCache while hidden and streaming, then reclaims fully once the stream is idle", async () => {
    const heavy = sample({ heapTotalBytes: 140 * MiB, webCacheReclaimableBytes: 6 * MiB });
    const { clock, calls, outcomes, reclaimer } = harness([heavy, sample({ heapTotalBytes: 140 * MiB }), heavy, sample()]);
    reclaimer.activity("stream-busy");
    reclaimer.setHidden(true);
    reclaimer.candidate("window-hidden");
    await clock.advance(30_000);
    assert.deepEqual(calls, ["sample", "clear-web-cache"]);
    assert.equal(outcomes.at(-1)?.kind, "web-cache");
    assert.equal(reclaimer.snapshot().deferredFull, true);
    assert.equal(clock.pending(), 0, "the deferral holds no timer: stream-idle arms the next one");
    reclaimer.activity("stream-idle");
    assert.equal(clock.pending(), 1);
    assert.equal(clock.nextAt(), clock.now() + 30_000);
    await clock.advance(30_000);
    assert.deepEqual(calls, ["sample", "clear-web-cache", "sample", "gc", "clear-web-cache"]);
    const full = outcomes.at(-1);
    assert.equal(full?.kind, "full");
    assert.equal(reclaimer.snapshot().deferredFull, false);
  });

  it("does not reclaim while a deferral holds and no gate besides the heap's is open", async () => {
    const { clock, calls, outcomes, reclaimer } = harness([sample({ heapTotalBytes: 140 * MiB })]);
    reclaimer.activity("stream-busy");
    reclaimer.candidate("window-hidden");
    await clock.advance(30_000);
    assert.deepEqual(calls, ["sample"]);
    assert.deepEqual(outcomes.at(-1), { kind: "skipped", reason: "deferred-while-streaming", gates: ["unused-heap"] });
  });

  it("applies the adaptive cooldown after a full reclaim", async () => {
    const heavy = sample({ heapTotalBytes: 140 * MiB });
    const { clock, calls, outcomes, reclaimer } = harness([heavy, sample(), heavy, sample()], 100);
    reclaimer.candidate("thread-switch");
    await clock.advance(20_000);
    assert.deepEqual(calls, ["sample", "gc", "sample"]);
    const full = outcomes.at(-1);
    assert.ok(full?.kind === "full");
    assert.equal(full.durationMs, 100);
    assert.equal(full.cooldownMs, 50_000);
    const cooldownUntil = clock.now() + 50_000;
    reclaimer.candidate("thread-switch");
    assert.equal(clock.nextAt(), cooldownUntil, "a candidate inside the cooldown waits for its end");
    await clock.advance(49_999);
    assert.equal(calls.length, 3);
    await clock.advance(1);
    assert.deepEqual(calls.slice(3), ["sample", "gc", "sample"]);
  });

  it("measures growth against a baseline that natural GC ratcheted down", async () => {
    const { clock, calls, outcomes, reclaimer } = harness([
      sample({ heapUsedBytes: 100 * MiB, heapTotalBytes: 104 * MiB }),
      sample({ heapUsedBytes: 70 * MiB, heapTotalBytes: 74 * MiB }),
      sample({ heapUsedBytes: 90 * MiB, heapTotalBytes: 94 * MiB }),
      sample({ heapUsedBytes: 71 * MiB, heapTotalBytes: 80 * MiB }),
    ]);
    for (let i = 0; i < 2; i += 1) {
      reclaimer.candidate("panel-close");
      await clock.advance(20_000);
    }
    assert.deepEqual(calls, ["sample", "sample"]);
    assert.equal(reclaimer.snapshot().baseline?.heapUsedBytes, 70 * MiB, "the heap shrank on its own: baseline follows it down");
    reclaimer.candidate("panel-close");
    await clock.advance(20_000);
    // 90 MiB is below the first baseline (100 MiB) but 20 MiB over the ratcheted one.
    assert.deepEqual(calls, ["sample", "sample", "sample", "gc", "sample"]);
    const full = outcomes.at(-1);
    assert.ok(full?.kind === "full");
    assert.deepEqual(full.gates, ["heap-growth"]);
    assert.equal(reclaimer.snapshot().baseline?.heapUsedBytes, 71 * MiB, "the post-reclaim sample is the new baseline");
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

  it("skips when the renderer gives no sample", async () => {
    const { clock, calls, outcomes, reclaimer } = harness([]);
    reclaimer.candidate("thread-switch");
    await clock.advance(20_000);
    assert.deepEqual(calls, ["sample"]);
    assert.deepEqual(outcomes, [{ kind: "skipped", reason: "no-sample", gates: [] }]);
    assert.equal(clock.pending(), 0);
  });

  it("runs one full reclaim per cooldown under critical pressure and keeps a refused request pending", async () => {
    const { clock, calls, reclaimer } = harness([sample()], 1_000);
    assert.equal(await reclaimer.pressure(), true);
    assert.equal(calls.filter((call) => call === "gc").length, 1);
    await clock.advance(60_000);
    assert.equal(await reclaimer.pressure(), false, "a 1 s GC earns a 300 s cooldown");
    assert.equal(await reclaimer.pressure(), false);
    assert.equal(reclaimer.armedTimerCount(), 1, "one pending request, one timer");
    assert.equal(calls.filter((call) => call === "gc").length, 1);
    await clock.advance(241_000);
    assert.equal(calls.filter((call) => call === "gc").length, 2, "the pending request ran when the cooldown ended");
    await clock.advance(600_000);
    assert.equal(calls.filter((call) => call === "gc").length, 2, "and only once");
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

  it("clears a reclaimable web cache under critical pressure and re-arms for a candidate that came meanwhile", async () => {
    const { calls, reclaimer } = harness([sample({ webCacheReclaimableBytes: 40 * MiB })]);
    const running = reclaimer.pressure();
    reclaimer.candidate("thread-switch");
    assert.equal(await running, true);
    assert.ok(calls.includes("clear-web-cache"));
    assert.equal(reclaimer.armedTimerCount(), 1, "the candidate keeps its quiet window");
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
