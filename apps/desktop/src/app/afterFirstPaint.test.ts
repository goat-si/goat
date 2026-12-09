import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createAfterFirstPaint, FIRST_PAINT_CAP_MS } from "./afterFirstPaint.ts";

// SB-01: work the first frame does not need waits for the first app window's paint (or the cap), then runs one task per
// macrotask. Timers and the macrotask queue are injected, so these tests step them by hand (no real time).
function harness(capMs = FIRST_PAINT_CAP_MS) {
  let clock = 1_000;
  const deferred: Array<() => void> = [];
  const timers = new Map<number, { callback: () => void; ms: number }>();
  let nextTimer = 1;
  const logs: string[] = [];
  const gate = createAfterFirstPaint({
    capMs,
    now: () => clock,
    setTimer: (callback, ms) => {
      const id = nextTimer++;
      timers.set(id, { callback, ms });
      return id;
    },
    clearTimer: (handle) => timers.delete(handle as number),
    defer: (callback) => deferred.push(callback),
    log: (line) => logs.push(line),
  });
  const drain = () => {
    let steps = 0;
    while (deferred.length > 0) {
      deferred.shift()!();
      steps += 1;
    }
    return steps;
  };
  return { gate, deferred, timers, logs, drain, advance: (ms: number) => (clock += ms) };
}

describe("afterFirstPaint (SB-01)", () => {
  it("holds work until the first window painted, then runs each task once, in order, in its own macrotask", () => {
    const h = harness();
    const ran: string[] = [];
    h.gate.arm();
    h.gate.run("cli shims", () => ran.push("cli shims"));
    h.gate.run("updater", () => ran.push("updater"));
    assert.equal(h.drain(), 0, "nothing runs before the first paint");
    assert.deepEqual(ran, []);
    h.advance(420);
    h.gate.painted("ready-to-show");
    assert.deepEqual(ran, [], "the paint handler itself never runs the work");
    assert.equal(h.deferred.length, 2, "one macrotask per task");
    h.deferred.shift()!();
    assert.deepEqual(ran, ["cli shims"]);
    h.drain();
    assert.deepEqual(ran, ["cli shims", "updater"]);
    assert.ok(h.logs.includes("boot: first app window painted (ready-to-show) 420 ms after it was created"), h.logs.join("\n"));
    assert.equal(h.timers.size, 0, "the paint clears the cap timer");
  });

  it("runs work queued after the paint on the next macrotask", () => {
    const h = harness();
    h.gate.arm();
    h.gate.painted("ready-to-show");
    let ran = 0;
    h.gate.run("late", () => (ran += 1));
    assert.equal(ran, 0);
    h.drain();
    assert.equal(ran, 1);
    assert.equal(h.gate.isPainted, true);
  });

  it("runs the held work when no window painted within the cap, and a later paint changes nothing", () => {
    const h = harness(10_000);
    let ran = 0;
    h.gate.arm();
    h.gate.run("updater", () => (ran += 1));
    const [timer] = [...h.timers.values()];
    assert.equal(timer?.ms, 10_000, "the cap starts when the first window is created");
    timer!.callback();
    h.drain();
    assert.equal(ran, 1);
    assert.ok(h.logs.some((line) => line.startsWith("boot: no app window painted within 10000 ms")), h.logs.join("\n"));
    h.gate.painted("ready-to-show");
    h.drain();
    assert.equal(ran, 1, "each task runs once");
    assert.equal(h.logs.filter((line) => line.startsWith("boot: first app window painted")).length, 0);
  });

  it("arms the cap once: later windows do not restart it", () => {
    const h = harness();
    h.gate.arm();
    h.gate.arm();
    assert.equal(h.timers.size, 1);
  });

  it("logs a task that throws and still runs the next one", () => {
    const h = harness();
    const ran: string[] = [];
    h.gate.arm();
    h.gate.run("cli shims", () => {
      throw new Error("EACCES");
    });
    h.gate.run("updater", () => ran.push("updater"));
    h.gate.painted("ready-to-show");
    h.drain();
    assert.deepEqual(ran, ["updater"]);
    assert.ok(h.logs.includes("boot: deferred cli shims failed: Error: EACCES"), h.logs.join("\n"));
  });

  it("drops held and already scheduled work when the app quits", () => {
    const h = harness();
    const ran: string[] = [];
    h.gate.arm();
    h.gate.run("held", () => ran.push("held"));
    h.gate.cancel();
    assert.equal(h.timers.size, 0, "the cap timer is cleared");
    h.gate.painted("ready-to-show");
    h.gate.run("late", () => ran.push("late"));
    h.drain();
    assert.deepEqual(ran, []);

    const scheduled = harness();
    const ranAfterQuit: string[] = [];
    scheduled.gate.arm();
    scheduled.gate.run("cli shims", () => ranAfterQuit.push("scheduled"));
    scheduled.gate.painted("ready-to-show");
    scheduled.gate.cancel();
    scheduled.drain();
    assert.deepEqual(ranAfterQuit, [], "a task already queued for the next macrotask does not run after the quit");
  });
});

