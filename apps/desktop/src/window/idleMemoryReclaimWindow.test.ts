import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { describe, it } from "node:test";
import { readFileSync } from "node:fs";
import type { RendererMemorySample } from "./idleMemoryReclaim.ts";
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

/** Answers every probe of one window with the current sample while something is awaited. */
function answering(
  reclaim: ReturnType<typeof setup>["reclaim"],
  probes: readonly ReclaimProbeRequest[],
  contents: unknown,
  mainFrame: unknown,
  current: () => RendererMemorySample,
) {
  let answered = probes.length;
  const answer = async <T>(clock: ReturnType<typeof fakeClock>, work: Promise<T>): Promise<T> => {
    let done = false;
    void work.finally(() => (done = true));
    for (let i = 0; i < 20 && !done; i++) {
      await clock.settle();
      for (; answered < probes.length; answered++) reclaim.sample({ sender: contents, senderFrame: mainFrame }, { id: probes[answered]?.id, ...current() });
    }
    return work;
  };
  return { answer };
}

describe("idle memory reclaim window wiring", () => {
  it("does nothing at all behind the kill switch", async () => {
    const { clock, probes, lines, reclaim } = setup(false);
    assert.deepEqual(lines, ["idle reclaim: off (GOAT2_RENDERER_IDLE_RECLAIM=0)"]);
    const { win, contents, mainFrame } = fakeWindow();
    reclaim.attach(win as never);
    assert.equal(win.listenerCount("hide"), 0);
    assert.equal(contents.listenerCount("input-event"), 0);
    win.emit("hide");
    reclaim.activity({ sender: contents, senderFrame: mainFrame }, "thread-switch");
    assert.equal(clock.pending(), 0);
    await clock.advance(120_000);
    assert.deepEqual(probes, []);
    assert.equal(reclaim.reclaimerFor(contents), null);
  });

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

  it("still succeeds when Memory.purgeMemory is unavailable and runs both commands on critical pressure", async () => {
    const { clock, probes, lines, reclaim } = setup();
    const { win, contents, mainFrame, debuggerCalls } = fakeWindow();
    const dbg = contents.debugger as { sendCommand: (method: string) => Promise<unknown> };
    const baseSend = dbg.sendCommand;
    let failPurge = true;
    dbg.sendCommand = async (method: string) => {
      debuggerCalls.push(method);
      if (method === "Memory.purgeMemory" && failPurge) throw new Error("unsupported");
      return {};
    };
    void baseSend;
    reclaim.attach(win as never);
    win.emit("hide");
    await clock.advance(30_000);
    reclaim.sample({ sender: contents, senderFrame: mainFrame }, { id: probes[0]?.id, ...heavySample });
    await clock.settle();
    reclaim.sample({ sender: contents, senderFrame: mainFrame }, { id: probes[1]?.id });
    await clock.settle();
    await clock.settle();
    assert.deepEqual(debuggerCalls, ["attach", "HeapProfiler.collectGarbage", "Memory.purgeMemory", "detach"]);
    reclaim.sample({ sender: contents, senderFrame: mainFrame }, { id: probes[2]?.id, ...lightSample });
    await clock.settle();
    await clock.settle();
    assert.doesNotMatch(lines.join("\n"), /without GC/u);

    failPurge = false;
    debuggerCalls.length = 0;
    // The full reclaim above started a cooldown; critical pressure waits for it like any other reclaim.
    await clock.advance(300_000);
    const { answer } = answering(reclaim, probes, contents, mainFrame, () => lightSample);
    assert.equal(await answer(clock, reclaim.reclaimOnMemoryPressure("critical")), 1);
    assert.deepEqual(debuggerCalls, ["attach", "HeapProfiler.collectGarbage", "Memory.purgeMemory", "detach"]);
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

  it("flushes renderer caches on warning even with small web cache, clears web cache when over threshold, and avoids renderers=0 / unanswered log spam", async () => {
    const { clock, probes, lines, reclaim } = setup();
    // With zero attached renderers, warning/critical return 0 silently with zero log spam.
    assert.equal(await reclaim.reclaimOnMemoryPressure("warning"), 0);
    assert.equal(await reclaim.reclaimOnMemoryPressure("critical"), 0);
    assert.deepEqual(lines, []);

    const { win, contents, mainFrame, debuggerCalls } = fakeWindow();
    reclaim.attach(win as never);
    let webCacheReclaimableBytes = 1 * MiB;
    const { answer } = answering(reclaim, probes, contents, mainFrame, () => ({ ...lightSample, webCacheReclaimableBytes }));
    // Warning with low web cache still flushes renderer JS caches and counts the renderer as reclaimed.
    assert.equal(await answer(clock, reclaim.reclaimOnMemoryPressure("warning")), 1);
    assert.deepEqual(probes.map((probe) => probe.op), ["sample", "flush-caches"]);
    assert.deepEqual(debuggerCalls, [], "a warning never pauses the page for a GC");

    // Warning with high web cache flushes JS caches AND clears web cache.
    webCacheReclaimableBytes = 40 * MiB;
    assert.equal(await answer(clock, reclaim.reclaimOnMemoryPressure("warning")), 1);
    assert.deepEqual(probes.map((probe) => probe.op), ["sample", "flush-caches", "sample", "flush-caches", "clear-web-cache"]);
    assert.deepEqual(debuggerCalls, [], "a warning never pauses the page for a GC");
    assert.deepEqual(lines, []);
  });

  it("takes renderer signals and samples only from the trusted top frame of that window", async () => {
    const { clock, probes, reclaim } = setup();
    const { win, contents, mainFrame, debuggerCalls } = fakeWindow();
    const other = fakeWindow();
    reclaim.attach(win as never);
    win.emit("show");
    reclaim.activity({ sender: contents, senderFrame: { name: "iframe" } }, "thread-switch");
    reclaim.activity({ sender: contents, senderFrame: mainFrame, trusted: false }, "thread-switch");
    reclaim.activity({ sender: other.contents, senderFrame: other.mainFrame }, "thread-switch");
    reclaim.activity({ sender: contents, senderFrame: mainFrame }, "window-hidden");
    assert.equal(clock.pending(), 0, "subframe, untrusted, unknown-window and unknown-kind signals arm nothing");
    reclaim.activity({ sender: contents, senderFrame: mainFrame }, "thread-switch");
    assert.equal(clock.pending(), 1);
    await clock.advance(20_000);
    const id = probes[0]?.id;
    reclaim.sample({ sender: contents, senderFrame: { name: "iframe" } }, { id, ...heavySample });
    reclaim.sample({ sender: other.contents, senderFrame: other.mainFrame }, { id, ...heavySample });
    reclaim.sample({ sender: contents, senderFrame: mainFrame, trusted: false }, { id, ...heavySample });
    await clock.settle();
    assert.deepEqual(debuggerCalls, [], "a sample from anywhere but the probed top frame is ignored");
    await clock.advance(5_000);
    assert.equal(clock.pending(), 0, "the unanswered probe timed out and the reclaim was skipped");
    assert.deepEqual(debuggerCalls, []);
  });

  it("feeds input, focus and stream state to the window's reclaimer and drops it when the window closes", async () => {
    const { clock, reclaim } = setup();
    const { win, contents, mainFrame } = fakeWindow();
    reclaim.attach(win as never);
    const reclaimer = reclaim.reclaimerFor(contents);
    assert.ok(reclaimer);
    assert.equal(reclaimer.snapshot().hidden, true, "a window created with show:false starts hidden");
    win.emit("show");
    assert.equal(reclaimer.snapshot().hidden, false);
    win.emit("minimize");
    assert.equal(reclaimer.snapshot().hidden, true);
    win.emit("restore");
    reclaim.activity({ sender: contents, senderFrame: mainFrame }, "stream-busy");
    assert.equal(reclaimer.snapshot().busy, true);
    contents.emit("did-navigate");
    assert.equal(reclaimer.snapshot().busy, false, "a new page starts idle");
    contents.emit("input-event", {}, { type: "keyDown" });
    assert.equal(clock.pending(), 1, "only the minimize armed a timer");
    win.emit("closed");
    assert.equal(clock.pending(), 0);
    assert.equal(reclaim.reclaimerFor(contents), null);
  });

  it("invokes onWindowHidden when a window is hidden or minimized", () => {
    const clock = fakeClock();
    let hiddenCalls = 0;
    const reclaim = createIdleMemoryReclaim<{ readonly sender: unknown; readonly senderFrame: unknown }>({
      enabled: true,
      clock,
      log: () => undefined,
      trusted: () => true,
      sendProbe: () => undefined,
      onWindowHidden: () => {
        hiddenCalls += 1;
      },
    });
    const { win } = fakeWindow();
    reclaim.attach(win as never);
    win.emit("show");
    win.emit("blur");
    assert.equal(hiddenCalls, 0);
    win.emit("hide");
    assert.equal(hiddenCalls, 1);
    win.emit("show");
    win.emit("minimize");
    assert.equal(hiddenCalls, 2);
    win.emit("closed");
  });

  it("never reaches guest webviews: the guest preload has no reclaim channel", () => {
    const guest = readFileSync(new URL("../preview/guestPreload.cts", import.meta.url), "utf8");
    assert.doesNotMatch(guest, /renderer-activity|renderer-memory|noteRendererActivity/u);
    const main = readFileSync(new URL("../main.ts", import.meta.url), "utf8");
    assert.doesNotMatch(main, /expose-gc|js-flags/u, "no global GC flag reaches any renderer, guests included");
  });
});
