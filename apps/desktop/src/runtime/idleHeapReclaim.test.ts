import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createMainIdleHeapReclaim, mainIdleHeapReclaimEnabled } from "./idleHeapReclaim.ts";

describe("main V8 idle_heap_reclaim", () => {
  it("honors GOAT2_MAIN_IDLE_HEAP_RECLAIM=0 kill switch and leaves globalThis.gc undefined", () => {
    assert.equal(mainIdleHeapReclaimEnabled({}), true);
    assert.equal(mainIdleHeapReclaimEnabled({ GOAT2_MAIN_IDLE_HEAP_RECLAIM: "0" }), false);
    assert.equal(mainIdleHeapReclaimEnabled({ GOAT2_MAIN_IDLE_HEAP_RECLAIM: "false" }), false);
    assert.equal(typeof (globalThis as { gc?: unknown }).gc, "undefined");
  });

  it("reclaims on forced reclaimNow using private V8 GC without exposing globalThis.gc", () => {
    const controller = createMainIdleHeapReclaim({
      enabled: true,
      log: () => undefined,
    });
    const res = controller.reclaimNow("test");
    assert.equal(res.reclaimed, true);
    assert.ok(res.beforeBytes > 0);
    assert.ok(res.afterBytes > 0);
    assert.equal(typeof (globalThis as { gc?: unknown }).gc, "undefined");
    assert.equal(controller.stats().reclaimCount, 1);
    controller.dispose();
  });

  it("debounces candidate events, cancels on activity, enforces adaptive cooldown, and holds zero timers at rest", () => {
    let nowMs = 10_000;
    let heapBytes = 140 * 1024 * 1024;
    let gcCalls = 0;
    const timers = new Map<number, () => void>();
    let seq = 0;

    const controller = createMainIdleHeapReclaim({
      enabled: true,
      log: () => undefined,
      getHeapUsedBytes: () => heapBytes,
      runGc: () => {
        gcCalls += 1;
        // First GC frees only 1 MiB -> triggers adaptive backoff cooldown.
        heapBytes -= 1 * 1024 * 1024;
      },
      clock: {
        now: () => nowMs,
        setTimer: (fn) => {
          seq += 1;
          timers.set(seq, fn);
          return seq;
        },
        clearTimer: (id) => {
          timers.delete(id as number);
        },
      },
    });

    // Zero timers armed at rest.
    assert.equal(timers.size, 0);

    // Candidate arms one debounce timer; activity cancels it.
    controller.noteCandidate("window-blur");
    assert.equal(timers.size, 1);
    controller.noteActivity();
    assert.equal(timers.size, 0);

    // Candidate fires once debounce elapses.
    controller.noteCandidate("window-hidden");
    assert.equal(timers.size, 1);
    const [timerId, fire] = [...timers.entries()][0]!;
    timers.delete(timerId);
    nowMs += 3_000;
    fire();
    assert.equal(gcCalls, 1);
    assert.equal(timers.size, 0);

    // Adaptive backoff cooldown (300 s) blocks immediate re-trigger.
    assert.equal(controller.stats().cooldownMs, 300_000);
    nowMs += 65_000;
    controller.noteCandidate("window-hidden");
    assert.equal(timers.size, 0);

    // After backoff expires, candidate arms again.
    nowMs += 240_000;
    controller.noteCandidate("window-hidden");
    assert.equal(timers.size, 1);

    controller.dispose();
    assert.equal(timers.size, 0);
  });

  it("reclaims under pressure only past the cooldown and the heap threshold, and never cancels an armed reclaim it skips", () => {
    let nowMs = 10_000;
    let heapBytes = 17 * 1024 * 1024;
    let gcCalls = 0;
    let armed = 0;
    const controller = createMainIdleHeapReclaim({
      enabled: true,
      log: () => undefined,
      getHeapUsedBytes: () => heapBytes,
      runGc: () => { gcCalls += 1; },
      clock: { now: () => nowMs, setTimer: () => { armed += 1; return armed; }, clearTimer: () => { armed -= 1; } },
    });
    assert.equal(controller.reclaimUnderPressure("watchdog").skippedReason, "below_threshold");
    heapBytes = 140 * 1024 * 1024;
    assert.equal(controller.reclaimUnderPressure("watchdog").reclaimed, true);
    nowMs += 299_000;
    assert.equal(controller.reclaimUnderPressure("watchdog").skippedReason, "cooldown");
    assert.equal(gcCalls, 1);
    nowMs += 1_000;
    controller.noteCandidate("window-blur");
    heapBytes = 17 * 1024 * 1024;
    assert.equal(controller.reclaimUnderPressure("watchdog").skippedReason, "below_threshold");
    assert.equal(armed, 1);
    assert.equal(controller.reclaimNow("rpc").reclaimed, true, "an explicit request still runs");
    controller.dispose();
  });
});
