// @vitest-environment jsdom
// P14-6: the page's reclaim passes run only after candidate events, share one idle callback, arm no timer, and one
// failing owner never stops the others.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { noteIdleReclaimCandidate, registerIdleReclaimer, setIdleReclaimBusy, type IdleReclaimPass } from "./idleMemoryReclaim.ts";

let idleQueue: Array<() => void> = [];
const unregister: Array<() => void> = [];

beforeEach(() => {
  idleQueue = [];
  vi.stubGlobal("requestIdleCallback", (run: () => void) => idleQueue.push(run));
  setIdleReclaimBusy(false);
});

afterEach(() => {
  for (const stop of unregister.splice(0)) stop();
  for (const run of idleQueue.splice(0)) run();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it("runs one pass per idle period after candidate events and arms no timer", () => {
  const timeouts = vi.spyOn(globalThis, "setTimeout");
  const intervals = vi.spyOn(globalThis, "setInterval");
  vi.spyOn(Date, "now").mockReturnValue(1_234_567);
  const passes: IdleReclaimPass[] = [];
  unregister.push(registerIdleReclaimer((pass) => passes.push(pass)));
  // At rest nothing is scheduled.
  expect(idleQueue).toHaveLength(0);
  setIdleReclaimBusy(true);
  noteIdleReclaimCandidate("thread-switch");
  noteIdleReclaimCandidate("panel-close");
  expect(idleQueue).toHaveLength(1);
  expect(passes).toHaveLength(0);
  idleQueue.shift()?.();
  expect(passes).toHaveLength(1);
  expect(passes[0]).toEqual({ now: 1_234_567, reason: "thread-switch", busy: true });
  // stream-idle clears busy for the pass it starts.
  noteIdleReclaimCandidate("stream-idle");
  idleQueue.shift()?.();
  expect(passes[1]).toMatchObject({ reason: "stream-idle", busy: false });
  expect(timeouts).not.toHaveBeenCalled();
  expect(intervals).not.toHaveBeenCalled();
});

it("takes window blur and a hidden document as candidates", () => {
  const reasons: string[] = [];
  unregister.push(registerIdleReclaimer(({ reason }) => reasons.push(reason)));
  window.dispatchEvent(new Event("blur"));
  idleQueue.shift()?.();
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
  try {
    document.dispatchEvent(new Event("visibilitychange"));
  } finally {
    Reflect.deleteProperty(document, "visibilityState");
  }
  idleQueue.shift()?.();
  expect(reasons).toEqual(["window-blur", "window-hidden"]);
});

it("asks for no idle callback while nothing is registered", () => {
  noteIdleReclaimCandidate("window-blur");
  expect(idleQueue).toHaveLength(0);
});

it("reports a failing reclaimer and still runs the others", () => {
  const reported: unknown[] = [];
  vi.stubGlobal("reportError", (error: unknown) => reported.push(error));
  const ran: string[] = [];
  unregister.push(registerIdleReclaimer(() => {
    throw new Error("broken owner");
  }));
  unregister.push(registerIdleReclaimer(() => ran.push("next")));
  noteIdleReclaimCandidate("window-blur");
  idleQueue.shift()?.();
  expect(ran).toEqual(["next"]);
  expect(reported).toHaveLength(1);
});

it("subscribes to desktop MessagePort RPC memory:watchdog events and reclaims immediately on critical", () => {
  const listeners = new Map<string, (payload: unknown) => void>();
  window.goat2Desktop = {
    platform: "linux",
    revealWindow: async () => undefined,
    setNotificationBadge: async () => undefined,
    rpc: {
      call: <T = unknown>() => Promise.resolve(undefined as T),
      isConnected: () => true,
      subscribe: (topic, listener) => {
        listeners.set(topic, listener);
        return () => {
          listeners.delete(topic);
        };
      },
    },
  };
  const reasons: string[] = [];
  unregister.push(registerIdleReclaimer(({ reason }) => reasons.push(reason)));
  const watchdogListener = listeners.get("memory:watchdog");
  expect(watchdogListener).toBeDefined();
  // Warning schedules an idle reclaim pass.
  watchdogListener?.({ severity: "warning", reason: "available_memory_low" });
  expect(reasons).toEqual([]);
  idleQueue.shift()?.();
  expect(reasons).toEqual(["memory-watchdog"]);
  // Critical runs immediately without waiting for requestIdleCallback.
  watchdogListener?.({ severity: "critical", reason: "available_memory_critical" });
  expect(reasons).toEqual(["memory-watchdog", "memory-watchdog"]);
  // The pressure is over: nothing to give back.
  watchdogListener?.({ severity: "normal", reason: "ok" });
  expect(idleQueue).toHaveLength(0);
  expect(reasons).toHaveLength(2);
  delete window.goat2Desktop;
});

it("runs a pass at once when main asks before its GC, and answers after the work the pass queued", async () => {
  let flush: (() => void | Promise<void>) | undefined;
  window.goat2Desktop = {
    platform: "darwin",
    revealWindow: async () => undefined,
    setNotificationBadge: async () => undefined,
    onMemoryFlushRequest: (listener) => {
      flush = listener;
      return () => undefined;
    },
  };
  try {
    const order: string[] = [];
    unregister.push(registerIdleReclaimer(({ reason }) => {
      order.push(reason);
      // A view the pass changed renders in one task and frees what it held in the next.
      const { port1, port2 } = new MessageChannel();
      port1.onmessage = ({ data }: MessageEvent<string>) => {
        order.push(data);
        if (data === "render") port2.postMessage("cleanup");
        else port1.close();
      };
      port2.postMessage("render");
    }));
    // A pass that waits for an idle period is covered by the flush and does not run again.
    noteIdleReclaimCandidate("thread-switch");
    expect(flush).toBeDefined();
    const answered = Promise.resolve(flush?.()).then(() => order.push("answered"));
    expect(order).toEqual(["memory-watchdog"]);
    await answered;
    expect(order).toEqual(["memory-watchdog", "render", "cleanup", "answered"]);
    idleQueue.shift()?.();
    expect(order).toHaveLength(4);
  } finally {
    delete window.goat2Desktop;
  }
});
