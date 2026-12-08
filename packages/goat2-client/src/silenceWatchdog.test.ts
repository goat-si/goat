import { describe, expect, it } from "vitest";
import type { TimerPort } from "./ports.ts";
import { createSilenceWatchdog } from "./silenceWatchdog.ts";

/** A manual clock and timer port: advance() runs due timers in order. */
function manualTimers() {
  let clock = 0;
  let nextId = 1;
  const pending = new Map<number, { readonly at: number; readonly run: () => void }>();
  const scheduled: number[] = [];
  const timers: TimerPort<number> = {
    setTimeout: (run, ms) => {
      const id = nextId++;
      pending.set(id, { at: clock + ms, run });
      scheduled.push(ms);
      return id;
    },
    clearTimeout: (id) => {
      pending.delete(id);
    },
  };
  const advance = (ms: number) => {
    const target = clock + ms;
    for (;;) {
      let due: [number, { readonly at: number; readonly run: () => void }] | undefined;
      for (const entry of pending) if (entry[1].at <= target && (!due || entry[1].at < due[1].at)) due = entry;
      if (!due) break;
      pending.delete(due[0]);
      clock = due[1].at;
      due[1].run();
    }
    clock = target;
  };
  return { timers, now: () => clock, advance, pending: () => pending.size, scheduled };
}

describe("createSilenceWatchdog", () => {
  it("fires once when no frame arrives within the timeout", () => {
    const t = manualTimers();
    let silent = 0;
    const watchdog = createSilenceWatchdog({ timeoutMs: 100, timers: t.timers, now: t.now, onSilent: () => silent++ });
    watchdog.start();
    t.advance(99);
    expect(silent).toBe(0);
    t.advance(1);
    expect(silent).toBe(1);
    expect(watchdog.active()).toBe(false);
    t.advance(1_000);
    expect(silent).toBe(1);
  });

  it("coalesces frames: touch() never re-arms the timer, the one timer reschedules for the time left", () => {
    const t = manualTimers();
    let silent = 0;
    const watchdog = createSilenceWatchdog({ timeoutMs: 100, timers: t.timers, now: t.now, onSilent: () => silent++ });
    watchdog.start();
    for (let i = 0; i < 3; i++) {
      t.advance(40);
      watchdog.touch();
      expect(watchdog.responsive()).toBe(true);
    }
    // Frames at 40, 80 and 120: the timer fired at 100 and rescheduled for 80 ms, then at 180 for 40 ms.
    expect(t.scheduled).toEqual([100, 80]);
    expect(t.pending()).toBe(1);
    t.advance(99);
    expect(silent).toBe(0);
    t.advance(1);
    expect(silent).toBe(1);
    expect(t.scheduled).toEqual([100, 80, 40]);
    expect(watchdog.responsive()).toBe(false);
  });

  it("stop() cancels the deadline", () => {
    const t = manualTimers();
    let silent = 0;
    const watchdog = createSilenceWatchdog({ timeoutMs: 100, timers: t.timers, now: t.now, onSilent: () => silent++ });
    watchdog.start();
    t.advance(50);
    watchdog.stop();
    t.advance(500);
    expect(silent).toBe(0);
    expect(t.pending()).toBe(0);
  });

  it("start() forgets earlier frames (a wake probe needs a frame after the wake)", () => {
    const t = manualTimers();
    let silent = 0;
    const watchdog = createSilenceWatchdog({ timeoutMs: 100, timers: t.timers, now: t.now, onSilent: () => silent++ });
    watchdog.touch();
    t.advance(10);
    watchdog.start();
    expect(watchdog.responsive()).toBe(false);
    t.advance(100);
    expect(silent).toBe(1);
  });

  it("start() again replaces the pending deadline instead of adding one", () => {
    const t = manualTimers();
    let silent = 0;
    const watchdog = createSilenceWatchdog({ timeoutMs: 100, timers: t.timers, now: t.now, onSilent: () => silent++ });
    watchdog.start();
    t.advance(60);
    watchdog.start();
    expect(t.pending()).toBe(1);
    t.advance(60);
    expect(silent).toBe(0);
    t.advance(40);
    expect(silent).toBe(1);
  });
});
