import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { DesktopPowerGuard } from "../app/DesktopPowerGuard.ts";
import {
  createCuaSafetyBridge,
  type CuaActivityState,
  type GlobalShortcutLike,
} from "./cuaSafetyBridge.ts";

function makeFakePowerMonitor() {
  const listeners = new Map<string, Set<() => void>>();
  return {
    on: (event: string, listener: () => void) => {
      const set = listeners.get(event) ?? new Set<() => void>();
      set.add(listener);
      listeners.set(event, set);
    },
    removeListener: (event: string, listener: () => void) => {
      listeners.get(event)?.delete(listener);
    },
    emit: (event: string) => {
      for (const listener of listeners.get(event) ?? []) listener();
    },
    listenerCount: (event: string) => listeners.get(event)?.size ?? 0,
  };
}

function makeFakeGlobalShortcut() {
  const registered = new Map<string, () => void>();
  const registerCalls: string[] = [];
  const unregisterCalls: string[] = [];
  const api: GlobalShortcutLike & {
    trigger(accelerator: string): void;
    registerCalls: string[];
    unregisterCalls: string[];
  } = {
    register: (accelerator, callback) => {
      registerCalls.push(accelerator);
      registered.set(accelerator, callback);
      return true;
    },
    unregister: (accelerator) => {
      unregisterCalls.push(accelerator);
      registered.delete(accelerator);
    },
    isRegistered: (accelerator) => registered.has(accelerator),
    trigger: (accelerator) => {
      const cb = registered.get(accelerator);
      assert.ok(cb, `Expected ${accelerator} shortcut to be registered`);
      cb();
    },
    registerCalls,
    unregisterCalls,
  };
  return api;
}

function makeFakePowerGuard() {
  let nextId = 1;
  const started = new Map<number, string>();
  const guard = new DesktopPowerGuard({
    powerSaveBlocker: {
      start: (mode) => {
        const id = nextId++;
        started.set(id, mode);
        return id;
      },
      stop: (id) => {
        started.delete(id);
      },
      isStarted: (id) => started.has(id),
    },
  });
  return { guard, started };
}

function makeControllableNdjsonStream() {
  const encoder = new TextEncoder();
  let controller: ReadableStreamDefaultController<Uint8Array> | undefined;
  const stream = new ReadableStream<Uint8Array>({
    start(ctrl) {
      controller = ctrl;
    },
  });
  return {
    stream,
    pushState(state: CuaActivityState) {
      controller?.enqueue(encoder.encode(`${JSON.stringify(state)}\n`));
    },
    pushRaw(text: string) {
      controller?.enqueue(encoder.encode(text));
    },
    close() {
      controller?.close();
    },
    error(err: Error) {
      controller?.error(err);
    },
  };
}

interface RecordedPost {
  readonly path: string;
  readonly auth: string | null;
  readonly body: unknown;
}

async function flushMicrotasks(): Promise<void> {
  for (let i = 0; i < 6; i++) {
    await new Promise<void>((resolve) => setImmediate(resolve));
  }
}

describe("cuaSafetyBridge", () => {
  it("tracks CUA activity, toggles powerSaveBlocker and Escape fallback only when escapeTapAvailable is false", async () => {
    const powerMonitor = makeFakePowerMonitor();
    const globalShortcut = makeFakeGlobalShortcut();
    const { guard } = makeFakePowerGuard();
    const ndjson = makeControllableNdjsonStream();
    const posts: RecordedPost[] = [];
    let eventsAuth: string | null = null;

    const fakeFetch: typeof globalThis.fetch = async (input, init) => {
      const url = new URL(typeof input === "string" ? input : input.toString());
      const headers = new Headers(init?.headers);
      if (url.pathname === "/lifecycle/cua/events") {
        eventsAuth = headers.get("authorization");
        return new Response(ndjson.stream, {
          status: 200,
          headers: { "content-type": "application/x-ndjson" },
        });
      }
      posts.push({
        path: url.pathname,
        auth: headers.get("authorization"),
        body: typeof init?.body === "string" ? JSON.parse(init.body) : undefined,
      });
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    };

    const bridge = createCuaSafetyBridge({
      powerMonitor,
      globalShortcut,
      powerGuard: guard,
      fetch: fakeFetch,
    });
    bridge.start();
    bridge.updateHost({ port: 3873, token: "tok-1" });
    await flushMicrotasks();

    assert.equal(eventsAuth, "Bearer tok-1");
    assert.equal(guard.activeMode(), null);
    assert.equal(globalShortcut.isRegistered?.("Escape"), false);

    // Active with native escape tap available: holds display sleep, does NOT hijack Escape.
    ndjson.pushState({
      active: true,
      emergencyStopped: false,
      sessionLocked: false,
      escapeTapAvailable: true,
    });
    await flushMicrotasks();
    assert.equal(guard.activeMode(), "prevent-display-sleep");
    assert.equal(globalShortcut.isRegistered?.("Escape"), false);
    assert.equal(globalShortcut.registerCalls.length, 0);

    // Native escape tap unavailable: registers global Escape fallback immediately.
    ndjson.pushState({
      active: true,
      emergencyStopped: false,
      sessionLocked: false,
      escapeTapAvailable: false,
    });
    await flushMicrotasks();
    assert.equal(guard.activeMode(), "prevent-display-sleep");
    assert.equal(globalShortcut.isRegistered?.("Escape"), true);
    assert.equal(globalShortcut.registerCalls.length, 1);

    // Pressing Escape immediately unregisters itself, releases power hold, and triggers emergency-stop.
    globalShortcut.trigger("Escape");
    await flushMicrotasks();
    assert.equal(globalShortcut.isRegistered?.("Escape"), false);
    assert.equal(guard.activeMode(), null);
    assert.deepEqual(posts, [
      {
        path: "/lifecycle/cua/emergency-stop",
        auth: "Bearer tok-1",
        body: { reason: "Stopped computer use (Esc)" },
      },
    ]);

    bridge.dispose();
  });

  it("unregisters Escape and releases power hold immediately on host null or stream drop, and reconnects with backoff", async () => {
    const powerMonitor = makeFakePowerMonitor();
    const globalShortcut = makeFakeGlobalShortcut();
    const { guard } = makeFakePowerGuard();
    const streams = [makeControllableNdjsonStream(), makeControllableNdjsonStream()];
    let streamCalls = 0;
    const timers: Array<{ delayMs: number; fn: () => void; cleared: boolean }> = [];

    const fakeFetch: typeof globalThis.fetch = async (input) => {
      const url = new URL(typeof input === "string" ? input : input.toString());
      if (url.pathname === "/lifecycle/cua/events") {
        const s = streams[streamCalls++] ?? makeControllableNdjsonStream();
        return new Response(s.stream, { status: 200 });
      }
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    };

    const bridge = createCuaSafetyBridge({
      powerMonitor,
      globalShortcut,
      powerGuard: guard,
      fetch: fakeFetch,
      setTimer: (fn, delayMs) => {
        const handle = { delayMs, fn, cleared: false };
        timers.push(handle);
        return handle;
      },
      clearTimer: (handle) => {
        (handle as { cleared: boolean }).cleared = true;
      },
    });
    bridge.start();
    bridge.updateHost({ port: 3999, token: "tok-2" });
    await flushMicrotasks();

    streams[0]?.pushState({
      active: true,
      emergencyStopped: false,
      sessionLocked: false,
      escapeTapAvailable: false,
    });
    await flushMicrotasks();
    assert.equal(guard.activeMode(), "prevent-display-sleep");
    assert.equal(globalShortcut.isRegistered?.("Escape"), true);

    // Stream drops -> immediately drops holds and schedules bounded reconnect.
    streams[0]?.close();
    await flushMicrotasks();
    assert.equal(guard.activeMode(), null);
    assert.equal(globalShortcut.isRegistered?.("Escape"), false);
    assert.equal(timers.length, 1);
    assert.equal(timers[0]?.delayMs, 500);

    // Fire reconnect timer -> second stream connects.
    timers[0]?.fn();
    await flushMicrotasks();
    assert.equal(streamCalls, 2);

    streams[1]?.pushState({
      active: true,
      emergencyStopped: false,
      sessionLocked: false,
      escapeTapAvailable: false,
    });
    await flushMicrotasks();
    assert.equal(globalShortcut.isRegistered?.("Escape"), true);

    // Host becomes null -> releases holds and unregisters Escape immediately.
    bridge.updateHost(null);
    assert.equal(guard.activeMode(), null);
    assert.equal(globalShortcut.isRegistered?.("Escape"), false);

    bridge.dispose();
  });

  it("syncs lock/unlock/suspend/resume/user-switch transitions and always invalidates readiness on wake/unlock", async () => {
    const powerMonitor = makeFakePowerMonitor();
    const globalShortcut = makeFakeGlobalShortcut();
    const { guard } = makeFakePowerGuard();
    const ndjson = makeControllableNdjsonStream();
    const posts: RecordedPost[] = [];

    const fakeFetch: typeof globalThis.fetch = async (input, init) => {
      const url = new URL(typeof input === "string" ? input : input.toString());
      const headers = new Headers(init?.headers);
      if (url.pathname === "/lifecycle/cua/events") {
        return new Response(ndjson.stream, { status: 200 });
      }
      posts.push({
        path: url.pathname,
        auth: headers.get("authorization"),
        body: typeof init?.body === "string" ? JSON.parse(init.body) : undefined,
      });
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    };

    const bridge = createCuaSafetyBridge({
      powerMonitor,
      globalShortcut,
      powerGuard: guard,
      fetch: fakeFetch,
    });
    bridge.start();
    bridge.updateHost({ port: 3873, token: "tok-3" });
    await flushMicrotasks();

    // Even while CUA is inactive, unlock-screen invalidates readiness cache.
    powerMonitor.emit("unlock-screen");
    await flushMicrotasks();
    assert.ok(
      posts.some((p) => p.path === "/lifecycle/cua/invalidate-readiness"),
      "Expected unlock-screen while idle to invalidate readiness",
    );
    posts.length = 0;

    // Activate CUA with fallback Esc.
    ndjson.pushState({
      active: true,
      emergencyStopped: false,
      sessionLocked: false,
      escapeTapAvailable: false,
    });
    await flushMicrotasks();
    assert.equal(guard.activeMode(), "prevent-display-sleep");
    assert.equal(globalShortcut.isRegistered?.("Escape"), true);

    // Overlapping suspend + lock-screen immediately drop holds and notify host.
    powerMonitor.emit("suspend");
    powerMonitor.emit("lock-screen");
    await flushMicrotasks();
    assert.equal(guard.activeMode(), null);
    assert.equal(globalShortcut.isRegistered?.("Escape"), false);
    assert.deepEqual(posts, [
      {
        path: "/lifecycle/cua/session-lock",
        auth: "Bearer tok-3",
        body: { locked: true, reasons: ["system_suspended"], invalidateReadiness: true },
      },
      {
        path: "/lifecycle/cua/session-lock",
        auth: "Bearer tok-3",
        body: {
          locked: true,
          reasons: ["screen_locked", "system_suspended"],
          invalidateReadiness: true,
        },
      },
    ]);
    posts.length = 0;

    // Resume clears only system_suspended -> still locked because screen_locked remains.
    powerMonitor.emit("resume");
    await flushMicrotasks();
    assert.deepEqual(posts, [
      {
        path: "/lifecycle/cua/session-lock",
        auth: "Bearer tok-3",
        body: { locked: true, reasons: ["screen_locked"], invalidateReadiness: true },
      },
      {
        path: "/lifecycle/cua/invalidate-readiness",
        auth: "Bearer tok-3",
        body: undefined,
      },
    ]);
    posts.length = 0;

    // Unlock clears final lock reason -> locked becomes false.
    powerMonitor.emit("unlock-screen");
    await flushMicrotasks();
    assert.deepEqual(posts, [
      {
        path: "/lifecycle/cua/session-lock",
        auth: "Bearer tok-3",
        body: { locked: false, reasons: [], invalidateReadiness: true },
      },
      {
        path: "/lifecycle/cua/invalidate-readiness",
        auth: "Bearer tok-3",
        body: undefined,
      },
    ]);
    posts.length = 0;

    // Explicit invalidateReadiness() (e.g. TCC guide close).
    await bridge.invalidateReadiness();
    assert.deepEqual(posts, [
      {
        path: "/lifecycle/cua/invalidate-readiness",
        auth: "Bearer tok-3",
        body: undefined,
      },
    ]);

    // Dispose detaches all powerMonitor listeners and releases Escape + power hold.
    bridge.dispose();
    assert.equal(powerMonitor.listenerCount("lock-screen"), 0);
    assert.equal(powerMonitor.listenerCount("unlock-screen"), 0);
    assert.equal(powerMonitor.listenerCount("suspend"), 0);
    assert.equal(powerMonitor.listenerCount("resume"), 0);
    assert.equal(powerMonitor.listenerCount("user-did-resign-active"), 0);
    assert.equal(powerMonitor.listenerCount("user-did-become-active"), 0);
    assert.equal(guard.activeMode(), null);
    assert.equal(globalShortcut.isRegistered?.("Escape"), false);
  });
});
