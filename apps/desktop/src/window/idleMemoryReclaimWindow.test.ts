import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { describe, it } from "node:test";
import { readFileSync } from "node:fs";
import { createIdleMemoryReclaim, RECLAIM_FLUSH_TIMEOUT_MS, type ReclaimProbeRequest } from "./idleMemoryReclaimWindow.ts";

const MiB = 1024 * 1024;

function fakeClock(start = 5_000_000) {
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
    clearTimer: (handle: unknown) => void timers.delete(handle as number),
    pending: () => timers.size,
    async advance(ms: number): Promise<void> {
      const target = current + ms;
      for (;;) {
        const due = [...timers.entries()].filter(([, t]) => t.at <= target).sort((a, b) => a[1].at - b[1].at)[0];
        if (due === undefined) break;
        timers.delete(due[0]);
        current = due[1].at;
        due[1].run();
        await settle();
      }
      current = Math.max(current, target);
      await settle();
    },
    settle,
  };
}

function fakeWindow() {
  const win = new EventEmitter() as EventEmitter & Record<string, unknown>;
  const contents = new EventEmitter() as EventEmitter & Record<string, unknown>;
  const mainFrame = { name: "main" };
  const debuggerCalls: string[] = [];
  let attached = false;
  Object.assign(contents, {
    id: 7,
    mainFrame,
    isDestroyed: () => false,
    debugger: {
      isAttached: () => attached,
      attach: () => {
        attached = true;
        debuggerCalls.push("attach");
      },
      detach: () => {
        attached = false;
        debuggerCalls.push("detach");
      },
      sendCommand: async (method: string) => {
        debuggerCalls.push(method);
        return {};
      },
    },
  });
  let visible = false;
  Object.assign(win, {
    webContents: contents,
    isDestroyed: () => false,
    isVisible: () => visible,
    isMinimized: () => false,
    setVisible: (value: boolean) => (visible = value),
  });
  return { win, contents, mainFrame, debuggerCalls };
}

function setup(enabled = true) {
  const clock = fakeClock();
  const probes: ReclaimProbeRequest[] = [];
  const lines: string[] = [];
  const reclaim = createIdleMemoryReclaim<{ readonly sender: unknown; readonly senderFrame: unknown; readonly trusted?: boolean }>({
    enabled,
    clock,
    log: (line) => lines.push(line),
    trusted: (event) => event.trusted !== false,
    sendProbe: (_contents, request) => probes.push(request),
  });
  return { clock, probes, lines, reclaim };
}

const heavySample = { heapUsedBytes: 100 * MiB, heapTotalBytes: 140 * MiB, blinkAllocatedBytes: 20 * MiB, webCacheReclaimableBytes: 0 };
const lightSample = { heapUsedBytes: 80 * MiB, heapTotalBytes: 84 * MiB, blinkAllocatedBytes: 20 * MiB, webCacheReclaimableBytes: 0 };

describe("idle memory reclaim window wiring", () => {
  it("arms on hide, probes the renderer's top frame, collects garbage and purges memory through the page's own debugger", async () => {
    const { clock, probes, lines, reclaim } = setup();
    const { win, contents, mainFrame, debuggerCalls } = fakeWindow();
    reclaim.attach(win as never);
    assert.equal(clock.pending(), 0, "attaching arms nothing");
    win.emit("hide");
    assert.equal(clock.pending(), 1);
    await clock.advance(30_000);
    assert.deepEqual(probes.map((p) => p.op), ["sample"]);
    reclaim.sample({ sender: contents, senderFrame: mainFrame }, { id: probes[0]?.id, ...heavySample });
    await clock.settle();
    await clock.settle();
    assert.deepEqual(probes.map((p) => p.op), ["sample", "flush-caches"]);
    assert.deepEqual(debuggerCalls, [], "the page drops its caches before the GC");
    reclaim.sample({ sender: contents, senderFrame: mainFrame }, { id: probes[1]?.id });
    await clock.settle();
    await clock.settle();
    assert.deepEqual(debuggerCalls, ["attach", "HeapProfiler.collectGarbage", "Memory.purgeMemory", "detach"]);
    assert.deepEqual(probes.map((p) => p.op), ["sample", "flush-caches", "sample"]);
    reclaim.sample({ sender: contents, senderFrame: mainFrame }, { id: probes[2]?.id, ...lightSample });
    await clock.settle();
    await clock.settle();
    assert.equal(clock.pending(), 0, "nothing stays armed after the reclaim");
    assert.match(lines.join("\n"), /idle reclaim: full \(unused-heap\)/u);
  });

  it("leaves a debugger someone else attached in place", async () => {
    const { clock, probes, reclaim } = setup();
    const { win, contents, mainFrame, debuggerCalls } = fakeWindow();
    (contents.debugger as { attach: () => void }).attach();
    debuggerCalls.length = 0;
    reclaim.attach(win as never);
    win.emit("show");
    win.emit("blur");
    await clock.advance(20_000);
    reclaim.sample({ sender: contents, senderFrame: mainFrame }, { id: probes[0]?.id, ...heavySample });
    await clock.settle();
    reclaim.sample({ sender: contents, senderFrame: mainFrame }, { id: probes[1]?.id });
    await clock.settle();
    assert.deepEqual(debuggerCalls, ["HeapProfiler.collectGarbage", "Memory.purgeMemory"]);
  });

  it("collects without the flush when the page does not answer it in time, and ignores a late answer", async () => {
    const { clock, probes, lines, reclaim } = setup();
    const { win, contents, mainFrame, debuggerCalls } = fakeWindow();
    const page = { sender: contents, senderFrame: mainFrame };
    reclaim.attach(win as never);
    const work = reclaim.reclaimOnMemoryPressure("critical");
    await clock.settle();
    reclaim.sample(page, { id: probes[0]?.id, ...heavySample });
    await clock.settle();
    assert.equal(probes[1]?.op, "flush-caches");
    await clock.advance(RECLAIM_FLUSH_TIMEOUT_MS - 1);
    assert.deepEqual(debuggerCalls, []);
    // A subframe cannot end the wait.
    reclaim.sample({ sender: contents, senderFrame: { name: "iframe" } }, { id: probes[1]?.id });
    await clock.settle();
    assert.deepEqual(debuggerCalls, []);
    await clock.advance(1);
    const collected = ["attach", "HeapProfiler.collectGarbage", "Memory.purgeMemory", "detach"];
    assert.deepEqual(debuggerCalls, collected);
    assert.match(lines.join("\n"), /idle reclaim: cache flush unanswered/u);
    reclaim.sample(page, { id: probes[1]?.id });
    reclaim.sample(page, { id: probes[2]?.id, ...lightSample });
    assert.equal(await work, 1);
    assert.deepEqual(debuggerCalls, collected);
    assert.equal(clock.pending(), 0);
  });

  it("never attaches the debugger of a window that closed while its page was flushing", async () => {
    const { clock, probes, reclaim } = setup();
    const { win, contents, mainFrame, debuggerCalls } = fakeWindow();
    reclaim.attach(win as never);
    const work = reclaim.reclaimOnMemoryPressure("critical");
    await clock.settle();
    reclaim.sample({ sender: contents, senderFrame: mainFrame }, { id: probes[0]?.id, ...heavySample });
    await clock.settle();
    assert.equal(probes[1]?.op, "flush-caches");
    contents.isDestroyed = () => true;
    win.emit("closed");
    await work;
    assert.deepEqual(debuggerCalls, []);
  });

  it("never reaches guest webviews: the guest preload has no reclaim channel", () => {
    const guest = readFileSync(new URL("../preview/guestPreload.cts", import.meta.url), "utf8");
    assert.doesNotMatch(guest, /renderer-activity|renderer-memory|noteRendererActivity/u);
    const main = readFileSync(new URL("../main.ts", import.meta.url), "utf8");
    assert.doesNotMatch(main, /expose-gc|js-flags/u, "no global GC flag reaches any renderer, guests included");
  });
});
