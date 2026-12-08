import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import { DesktopPowerGuard } from "../app/DesktopPowerGuard.ts";
import {
  createCuaSafetyBridge,
  type CuaActivityState,
  type GlobalShortcutLike,
} from "./cuaSafetyBridge.ts";

function makeFakePowerMonitor(idleState = "active") {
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
    getSystemIdleState: () => idleState,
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
    close() {
      controller?.close();
    },
  };
}

interface RecordedPost {
  readonly path: string;
  readonly auth: string | null;
  readonly body: unknown;
}

async function flushMicrotasks(): Promise<void> {
  for (let i = 0; i < 8; i++) {
    await new Promise<void>((resolve) => setImmediate(resolve));
  }
}

describe("cuaSafetyBridge", () => {
  for (const kind of ["eof", "abort"] as const) {
    it(`cancels the reader before releasing it on ${kind}`, async () => {
      const calls: string[] = [];
      let abortRead: (() => void) | undefined;
      const reader = {
        read: () => kind === "eof" ? Promise.resolve({ done: true }) : new Promise<never>((_resolve, reject) => { abortRead = () => reject(new Error("aborted")); }),
        cancel: async () => { calls.push("cancel"); },
        releaseLock: () => { calls.push("release"); },
      };
      const bridge = createCuaSafetyBridge({
        powerMonitor: makeFakePowerMonitor(), globalShortcut: makeFakeGlobalShortcut(), powerGuard: makeFakePowerGuard().guard,
        fetch: async (input, init) => {
          if (!String(input).endsWith("/events")) return new Response(null, { status: 200 });
          init?.signal?.addEventListener("abort", () => abortRead?.());
          return { ok: true, body: { getReader: () => reader } } as unknown as Response;
        },
        setTimer: () => 1, clearTimer: () => {},
      });
      bridge.updateHost({ port: 1234, token: "test" });
      await flushMicrotasks();
      if (kind === "abort") bridge.dispose();
      await flushMicrotasks();
      assert.deepEqual(calls, ["cancel", "release"]);
      bridge.dispose();
    });
  }
  it("cancels an overflowing stream before releasing its reader without applying the remainder", async () => {
    const calls: string[] = [];
    const holds: unknown[] = [];
    const active = JSON.stringify({ active: true, emergencyStopped: false, sessionLocked: false, escapeTapAvailable: true });
    const reader = {
      read: async () => ({ done: false, value: new TextEncoder().encode(` ${" ".repeat(65_536)}${active}`) }),
      cancel: async () => { calls.push("cancel"); },
      releaseLock: () => { calls.push("release"); },
    };
    const bridge = createCuaSafetyBridge({
      powerMonitor: makeFakePowerMonitor(), globalShortcut: makeFakeGlobalShortcut(), powerGuard: { set: (_key, mode) => { holds.push(mode); } },
      fetch: async (input) => String(input).endsWith("/events")
        ? ({ ok: true, body: { getReader: () => reader } } as unknown as Response)
        : new Response(null, { status: 200 }),
      setTimer: () => 1, clearTimer: () => {},
    });
    bridge.updateHost({ port: 1234, token: "test" });
    await flushMicrotasks();
    assert.deepEqual(calls, ["cancel", "release"]);
    assert.ok(!holds.includes("prevent-display-sleep"));
    assert.equal(bridge.snapshot().activity.active, false);
    bridge.dispose();
  });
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
    // Initial connect reconciles current unlocked state so an attached host never stays stale-locked.
    assert.deepEqual(posts, [
      {
        path: "/lifecycle/cua/session-lock",
        auth: "Bearer tok-1",
        body: { locked: false, reasons: [], invalidateReadiness: true },
      },
    ]);
    posts.length = 0;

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

  // NEW-P1-ESC: a bare global Escape cannot tell the driver's synthesized Esc from a person's, so
  // on macOS it must stay unregistered whenever the helper's own tap (which can) is available,
  // including when the host reports the tap only after a session is already active.
  it("never holds a bare Escape on macOS while the helper's native tap is available, also when it arrives mid-session", async () => {
    const globalShortcut = makeFakeGlobalShortcut();
    const { guard } = makeFakePowerGuard();
    const ndjson = makeControllableNdjsonStream();
    const posts: string[] = [];
    const bridge = createCuaSafetyBridge({
      powerMonitor: makeFakePowerMonitor(),
      globalShortcut,
      powerGuard: guard,
      platform: "darwin",
      fetch: async (input) => {
        const url = new URL(typeof input === "string" ? input : input.toString());
        if (url.pathname === "/lifecycle/cua/events") return new Response(ndjson.stream, { status: 200 });
        posts.push(url.pathname);
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      },
    });
    bridge.start();
    bridge.updateHost({ port: 3873, token: "tok-esc" });
    await flushMicrotasks();
    const active = { active: true, emergencyStopped: false, sessionLocked: false };

    // Active with the helper's tap from the first line: Escape is never registered.
    ndjson.pushState({ ...active, escapeTapAvailable: true });
    await flushMicrotasks();
    assert.equal(guard.activeMode(), "prevent-display-sleep");
    assert.deepEqual(globalShortcut.registerCalls, []);
    assert.equal(bridge.snapshot().escapeCapability.reason, "native_tap");

    // Until the running helper's overlay channel reports its tap (an older helper never does,
    // a failed tapCreate reports false) the host reports none: the fallback holds Escape.
    ndjson.pushState({ ...active, escapeTapAvailable: false });
    await flushMicrotasks();
    assert.equal(globalShortcut.isRegistered?.("Escape"), true);

    // The tap becomes available while the session stays active: Escape is released at once.
    ndjson.pushState({ ...active, escapeTapAvailable: true });
    await flushMicrotasks();
    assert.equal(globalShortcut.isRegistered?.("Escape"), false);
    assert.deepEqual(globalShortcut.unregisterCalls, ["Escape"]);
    assert.equal(bridge.snapshot().escapeRegistered, false);
    assert.equal(bridge.snapshot().escapeCapability.nativeTapAvailable, true);

    // Repeated active lines keep it released; the session is still guarded and nothing stopped it.
    ndjson.pushState({ ...active, escapeTapAvailable: true });
    await flushMicrotasks();
    assert.deepEqual(globalShortcut.registerCalls, ["Escape"]);
    assert.equal(guard.activeMode(), "prevent-display-sleep");
    assert.ok(!posts.includes("/lifecycle/cua/emergency-stop"));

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

    streams[0]?.close();
    await flushMicrotasks();
    assert.equal(guard.activeMode(), null);
    assert.equal(globalShortcut.isRegistered?.("Escape"), false);
    assert.equal(timers.length, 1);
    assert.equal(timers[0]?.delayMs, 500);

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
    posts.length = 0;

    powerMonitor.emit("unlock-screen");
    await flushMicrotasks();
    assert.ok(
      posts.some((p) => p.path === "/lifecycle/cua/invalidate-readiness"),
      "Expected unlock-screen while idle to invalidate readiness",
    );
    posts.length = 0;

    ndjson.pushState({
      active: true,
      emergencyStopped: false,
      sessionLocked: false,
      escapeTapAvailable: false,
    });
    await flushMicrotasks();
    assert.equal(guard.activeMode(), "prevent-display-sleep");
    assert.equal(globalShortcut.isRegistered?.("Escape"), true);
    assert.equal(bridge.snapshot().escapeRegistered, true);
    assert.equal(bridge.snapshot().escapeCapability.escapeRegistered, true);

    powerMonitor.emit("suspend");
    powerMonitor.emit("lock-screen");
    await flushMicrotasks();
    assert.equal(guard.activeMode(), null);
    assert.equal(globalShortcut.isRegistered?.("Escape"), false);
    assert.equal(bridge.snapshot().escapeRegistered, false);
    assert.equal(bridge.snapshot().escapeCapability.escapeRegistered, false);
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

    await bridge.invalidateReadiness();
    assert.deepEqual(posts, [
      {
        path: "/lifecycle/cua/invalidate-readiness",
        auth: "Bearer tok-3",
        body: undefined,
      },
    ]);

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

  it("polls initial locked idle state on start, reconciles both locked and unlocked on reconnect, and serializes rapid lock->unlock POSTs", async () => {
    const powerMonitor = makeFakePowerMonitor("locked");
    const globalShortcut = makeFakeGlobalShortcut();
    const { guard } = makeFakePowerGuard();
    const posts: RecordedPost[] = [];
    const pendingResolvers: Array<() => void> = [];
    let holdPosts = false;

    const fakeFetch: typeof globalThis.fetch = async (input, init) => {
      const url = new URL(typeof input === "string" ? input : input.toString());
      const headers = new Headers(init?.headers);
      if (url.pathname === "/lifecycle/cua/events") {
        return new Response(makeControllableNdjsonStream().stream, { status: 200 });
      }
      const entry: RecordedPost = {
        path: url.pathname,
        auth: headers.get("authorization"),
        body: typeof init?.body === "string" ? JSON.parse(init.body) : undefined,
      };
      posts.push(entry);
      if (holdPosts) {
        await new Promise<void>((resolve) => pendingResolvers.push(resolve));
      }
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    };

    const bridge = createCuaSafetyBridge({
      powerMonitor,
      globalShortcut,
      powerGuard: guard,
      attachPowerMonitor: false,
      fetch: fakeFetch,
    });
    // attachPowerMonitor: false registers zero direct listeners on powerMonitor.
    bridge.start();
    assert.equal(powerMonitor.listenerCount("lock-screen"), 0);
    assert.equal(bridge.snapshot().lock.locked, true);
    assert.deepEqual(bridge.snapshot().lock.reasons, ["screen_locked"]);

    // Connecting while locked posts locked: true immediately.
    bridge.updateHost({ port: 3873, token: "tok-a" });
    await flushMicrotasks();
    assert.deepEqual(posts, [
      {
        path: "/lifecycle/cua/session-lock",
        auth: "Bearer tok-a",
        body: { locked: true, reasons: ["screen_locked"], invalidateReadiness: true },
      },
    ]);
    posts.length = 0;

    // Unlock via forwarded handlePowerEvent -> reconnect to new host posts locked: false.
    bridge.handlePowerEvent("unlock-screen");
    await flushMicrotasks();
    posts.length = 0;
    bridge.updateHost({ port: 3873, token: "tok-b" });
    await flushMicrotasks();
    assert.deepEqual(posts, [
      {
        path: "/lifecycle/cua/session-lock",
        auth: "Bearer tok-b",
        body: { locked: false, reasons: [], invalidateReadiness: true },
      },
    ]);
    posts.length = 0;

    // Rapid lock -> unlock while first POST is in flight must serialize strictly in order.
    holdPosts = true;
    bridge.handlePowerEvent("lock-screen");
    bridge.handlePowerEvent("unlock-screen");
    await flushMicrotasks();

    // Only the FIRST lock POST has been sent so far; unlock waits for lock to finish.
    assert.equal(posts.length, 1);
    assert.deepEqual(posts[0]?.body, {
      locked: true,
      reasons: ["screen_locked"],
      invalidateReadiness: true,
    });

    pendingResolvers.shift()?.();
    await flushMicrotasks();
    // Second POST is the unlock session-lock.
    assert.equal(posts.length, 2);
    assert.deepEqual(posts[1]?.body, {
      locked: false,
      reasons: [],
      invalidateReadiness: true,
    });

    pendingResolvers.shift()?.();
    await flushMicrotasks();
    // Third POST is invalidate-readiness after unlock.
    assert.equal(posts.length, 3);
    assert.equal(posts[2]?.path, "/lifecycle/cua/invalidate-readiness");

    pendingResolvers.shift()?.();
    bridge.dispose();
  });

  it("checks helper permission grants via host GET /lifecycle/cua/permissions and distinguishes unanswered/unreachable from missing", async () => {
    const powerMonitor = makeFakePowerMonitor();
    const globalShortcut = makeFakeGlobalShortcut();
    const { guard } = makeFakePowerGuard();
    let permResponse: () => Response = () =>
      new Response(
        JSON.stringify({
          state: "permission_missing",
          accessibility: "granted",
          screenRecording: "missing",
        }),
        { status: 200 },
      );
    const seenAuth: Array<string | null> = [];

    const fakeFetch: typeof globalThis.fetch = async (input, init) => {
      const url = new URL(typeof input === "string" ? input : input.toString());
      const headers = new Headers(init?.headers);
      if (url.pathname === "/lifecycle/cua/events") {
        return new Response(makeControllableNdjsonStream().stream, { status: 200 });
      }
      if (url.pathname === "/lifecycle/cua/permissions") {
        seenAuth.push(headers.get("authorization"));
        return permResponse();
      }
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    };

    const bridge = createCuaSafetyBridge({
      powerMonitor,
      globalShortcut,
      powerGuard: guard,
      fetch: fakeFetch,
    });

    // No host -> throws (unanswered, not falsely missing).
    await assert.rejects(() => bridge.checkPermissionGrant("accessibility"), /Host unavailable/i);

    bridge.updateHost({ port: 3873, token: "tok-perm" });
    await flushMicrotasks();

    assert.equal(await bridge.checkPermissionGrant("accessibility"), true);
    assert.equal(await bridge.checkPermissionGrant("screen-recording"), false);
    assert.deepEqual(seenAuth, ["Bearer tok-perm", "Bearer tok-perm"]);

    // Helper unreachable / identity unverified / unknown grant / HTTP error -> throws so guide shows unanswered.
    permResponse = () =>
      new Response(
        JSON.stringify({
          state: "helper_unreachable",
          accessibility: "unknown",
          screenRecording: "unknown",
        }),
        { status: 200 },
      );
    await assert.rejects(() => bridge.checkPermissionGrant("accessibility"), /helper_unreachable/);

    permResponse = () =>
      new Response(
        JSON.stringify({
          state: "identity_unverified",
          accessibility: "missing",
          screenRecording: "missing",
        }),
        { status: 200 },
      );
    await assert.rejects(() => bridge.checkPermissionGrant("screen-recording"), /identity_unverified/);

    permResponse = () =>
      new Response(
        JSON.stringify({
          state: "permission_missing",
          accessibility: "unknown",
          screenRecording: "missing",
        }),
        { status: 200 },
      );
    await assert.rejects(() => bridge.checkPermissionGrant("accessibility"), /unknown/);

    permResponse = () => new Response("error", { status: 503 });
    await assert.rejects(() => bridge.checkPermissionGrant("accessibility"), /503/);

    bridge.dispose();
  });

  it("WL-307: never registers global Escape on Windows or while inactive, and surfaces globalEscapeSupported:false diagnostic", async () => {
    const powerMonitor = makeFakePowerMonitor();
    const globalShortcut = makeFakeGlobalShortcut();
    const { guard } = makeFakePowerGuard();
    const ndjson = makeControllableNdjsonStream();
    const logs: string[] = [];
    const posts: Array<{ url: string }> = [];
    const capabilities: Array<{ globalEscapeSupported: boolean; reason: string; diagnostic: string | null }> = [];

    const fakeFetch: typeof globalThis.fetch = async (input) => {
      const urlStr = typeof input === "string" ? input : input.toString();
      const url = new URL(urlStr);
      if (url.pathname === "/lifecycle/cua/events") {
        return new Response(ndjson.stream, { status: 200 });
      }
      posts.push({ url: urlStr });
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    };

    const bridge = createCuaSafetyBridge({
      powerMonitor,
      globalShortcut,
      powerGuard: guard,
      platform: "win32",
      env: {},
      fetch: fakeFetch,
      log: (line) => logs.push(line),
      onEscapeCapabilityChange: (cap) => {
        capabilities.push({
          globalEscapeSupported: cap.globalEscapeSupported,
          reason: cap.reason,
          diagnostic: cap.diagnostic,
        });
      },
    });
    bridge.start();
    bridge.updateHost({ port: 3873, token: "tok-win" });
    await flushMicrotasks();

    // Inactive -> never registers Escape
    assert.equal(globalShortcut.registerCalls.length, 0);
    assert.equal(bridge.snapshot().escapeRegistered, false);

    // Active on Windows without native tap -> registers non-conflicting panic shortcut (NEVER bare Escape)
    ndjson.pushState({
      active: true,
      emergencyStopped: false,
      sessionLocked: false,
      escapeTapAvailable: false,
    });
    await flushMicrotasks();
    assert.equal(globalShortcut.isRegistered?.("Escape"), false, "bare Escape must never be grabbed on Windows");
    assert.equal(globalShortcut.isRegistered?.("CommandOrControl+Shift+Escape"), true);
    assert.equal(guard.activeMode(), "prevent-display-sleep");
    const snap = bridge.snapshot();
    assert.equal(snap.escapeRegistered, true);
    assert.equal(snap.globalEscapeSupported, true);
    assert.equal(snap.escapeCapability.reason, "global_shortcut_active");
    assert.equal(snap.escapeCapability.accelerator, "CommandOrControl+Shift+Escape");

    // Pressing Windows panic shortcut triggers /lifecycle/cua/emergency-stop and unregisters cleanly
    globalShortcut.trigger("CommandOrControl+Shift+Escape");
    await flushMicrotasks();
    assert.equal(globalShortcut.isRegistered?.("CommandOrControl+Shift+Escape"), false);
    assert.ok(posts.some((p) => p.url.endsWith("/lifecycle/cua/emergency-stop")));

    // Primary shortcut conflict falls back to Control+Alt+.
    const origRegister = globalShortcut.register;
    globalShortcut.register = (acc: string, cb: () => void) => {
      if (acc === "CommandOrControl+Shift+Escape") return false;
      return origRegister(acc, cb);
    };
    ndjson.pushState({
      active: true,
      emergencyStopped: false,
      sessionLocked: false,
      escapeTapAvailable: false,
    });
    await flushMicrotasks();
    assert.equal(globalShortcut.isRegistered?.("Control+Alt+."), true);
    assert.equal(bridge.snapshot().escapeCapability.accelerator, "Control+Alt+.");

    // Native tap available on Windows -> globalEscapeSupported flips true and unregisters Electron globalShortcut
    ndjson.pushState({
      active: true,
      emergencyStopped: false,
      sessionLocked: false,
      escapeTapAvailable: true,
    });
    await flushMicrotasks();
    assert.equal(globalShortcut.isRegistered?.("Control+Alt+."), false);
    assert.equal(bridge.snapshot().globalEscapeSupported, true);
    assert.equal(bridge.snapshot().escapeCapability.reason, "native_tap");

    bridge.dispose();
  });

  it("WL-307: surfaces explicit globalEscapeSupported:false diagnostic on Linux Wayland and on X11 registration failure", async () => {
    const fakeFetchFor = (stream: ReadableStream<Uint8Array>): typeof globalThis.fetch => async (input) => {
      const url = new URL(typeof input === "string" ? input : input.toString());
      if (url.pathname === "/lifecycle/cua/events") {
        return new Response(stream, { status: 200 });
      }
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    };

    // Case 1: Linux Wayland session
    const waylandStream = makeControllableNdjsonStream();
    const waylandShortcut = makeFakeGlobalShortcut();
    const waylandLogs: string[] = [];
    const waylandBridge = createCuaSafetyBridge({
      powerMonitor: makeFakePowerMonitor(),
      globalShortcut: waylandShortcut,
      powerGuard: makeFakePowerGuard().guard,
      platform: "linux",
      env: { XDG_SESSION_TYPE: "wayland", WAYLAND_DISPLAY: "wayland-0" },
      fetch: fakeFetchFor(waylandStream.stream),
      log: (line) => waylandLogs.push(line),
    });
    waylandBridge.start();
    waylandBridge.updateHost({ port: 3873, token: "tok-wl" });
    await flushMicrotasks();

    waylandStream.pushState({
      active: true,
      emergencyStopped: false,
      sessionLocked: false,
      escapeTapAvailable: false,
    });
    await flushMicrotasks();
    assert.equal(waylandShortcut.registerCalls.length, 0);
    assert.equal(waylandBridge.snapshot().escapeRegistered, false);
    assert.equal(waylandBridge.snapshot().globalEscapeSupported, false);
    assert.equal(waylandBridge.snapshot().escapeCapability.reason, "wayland_global_escape_unsupported");
    assert.match(waylandBridge.snapshot().escapeCapability.diagnostic ?? "", /Wayland/i);
    assert.ok(waylandLogs.some((line) => /Wayland/i.test(line)));
    waylandBridge.dispose();

    // Case 2: Linux X11 where globalShortcut.register returns false
    const x11Stream = makeControllableNdjsonStream();
    const failingShortcut: GlobalShortcutLike = {
      register: () => false,
      unregister: () => {},
      isRegistered: () => false,
    };
    const x11Bridge = createCuaSafetyBridge({
      powerMonitor: makeFakePowerMonitor(),
      globalShortcut: failingShortcut,
      powerGuard: makeFakePowerGuard().guard,
      platform: "linux",
      env: { XDG_SESSION_TYPE: "x11", DISPLAY: ":0" },
      fetch: fakeFetchFor(x11Stream.stream),
    });
    x11Bridge.start();
    x11Bridge.updateHost({ port: 3873, token: "tok-x11" });
    await flushMicrotasks();

    x11Stream.pushState({
      active: true,
      emergencyStopped: false,
      sessionLocked: false,
      escapeTapAvailable: false,
    });
    await flushMicrotasks();
    assert.equal(x11Bridge.snapshot().escapeRegistered, false);
    assert.equal(x11Bridge.snapshot().globalEscapeSupported, false);
    assert.equal(x11Bridge.snapshot().escapeCapability.reason, "global_shortcut_register_failed");
    assert.ok((x11Bridge.snapshot().escapeCapability.diagnostic ?? "").length > 0);
    x11Bridge.dispose();
  });

  it("WL-109: reconcileIdleState syncs locked/unlocked transitions on Linux/Windows even without powerMonitor events", async () => {
    let idleState = "active";
    const powerMonitor = {
      ...makeFakePowerMonitor(),
      getSystemIdleState: () => idleState,
    };
    const posts: RecordedPost[] = [];
    const ndjson = makeControllableNdjsonStream();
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

    const { guard } = makeFakePowerGuard();
    const bridge = createCuaSafetyBridge({
      powerMonitor,
      globalShortcut: makeFakeGlobalShortcut(),
      powerGuard: guard,
      platform: "linux",
      env: { XDG_SESSION_TYPE: "wayland" },
      fetch: fakeFetch,
    });
    bridge.start();
    bridge.updateHost({ port: 3873, token: "tok-idle" });
    await flushMicrotasks();
    posts.length = 0;

    ndjson.pushState({
      active: true,
      emergencyStopped: false,
      sessionLocked: false,
      escapeTapAvailable: false,
    });
    await flushMicrotasks();
    assert.equal(guard.activeMode(), "prevent-display-sleep");

    // Idle state becomes locked -> pauses display sleep hold and notifies host
    idleState = "locked";
    assert.equal(bridge.reconcileIdleState(), true);
    await flushMicrotasks();
    assert.equal(bridge.snapshot().lock.locked, true);
    assert.equal(guard.activeMode(), null);
    assert.deepEqual(posts, [
      {
        path: "/lifecycle/cua/session-lock",
        auth: "Bearer tok-idle",
        body: { locked: true, reasons: ["screen_locked"], invalidateReadiness: true },
      },
    ]);
    posts.length = 0;

    // Duplicate poll with same state is a no-op
    assert.equal(bridge.reconcileIdleState(), false);

    // Idle state returns to active -> unlocks and invalidates readiness
    idleState = "active";
    assert.equal(bridge.reconcileIdleState(), true);
    await flushMicrotasks();
    assert.equal(bridge.snapshot().lock.locked, false);
    assert.deepEqual(posts, [
      {
        path: "/lifecycle/cua/session-lock",
        auth: "Bearer tok-idle",
        body: { locked: false, reasons: [], invalidateReadiness: true },
      },
      {
        path: "/lifecycle/cua/invalidate-readiness",
        auth: "Bearer tok-idle",
        body: undefined,
      },
    ]);

    bridge.dispose();
  });

  it("B-F13: emergencyStop routes tray stop via HTTP /lifecycle/cua/emergency-stop and main.ts no longer constructs ComputerUseHostFeed", async () => {
    const powerMonitor = makeFakePowerMonitor();
    const globalShortcut = makeFakeGlobalShortcut();
    const { guard } = makeFakePowerGuard();
    const ndjson = makeControllableNdjsonStream();
    const posts: Array<{ path: string; auth: string | null; body: unknown }> = [];
    let stopStatus = 200;

    const fakeFetch: typeof globalThis.fetch = async (input, init) => {
      const url = new URL(typeof input === "string" ? input : input.toString());
      const headers = new Headers(init?.headers);
      if (url.pathname === "/lifecycle/cua/events") {
        return new Response(ndjson.stream, { status: 200 });
      }
      posts.push({
        path: url.pathname,
        auth: headers.get("authorization"),
        body: init?.body ? JSON.parse(String(init.body)) : undefined,
      });
      return new Response(JSON.stringify({ ok: stopStatus < 300 }), { status: stopStatus });
    };

    const bridge = createCuaSafetyBridge({
      powerMonitor,
      globalShortcut,
      powerGuard: guard,
      fetch: fakeFetch,
      platform: "darwin",
    });

    // No host -> returns false without throwing.
    assert.equal(await bridge.emergencyStop("Stopped from desktop tray"), false);

    bridge.updateHost({ port: 3873, token: "tok-tray" });
    await flushMicrotasks();
    posts.length = 0;

    ndjson.pushState({ active: true, emergencyStopped: false, sessionLocked: false, escapeTapAvailable: false });
    await flushMicrotasks();
    assert.equal(bridge.snapshot().escapeRegistered, true);
    assert.equal(guard.activeMode(), "prevent-display-sleep");

    // 200 OK -> posts /lifecycle/cua/emergency-stop and clears local guards.
    assert.equal(await bridge.emergencyStop("Stopped from desktop tray"), true);
    assert.deepEqual(posts, [
      {
        path: "/lifecycle/cua/emergency-stop",
        auth: "Bearer tok-tray",
        body: { reason: "Stopped from desktop tray" },
      },
    ]);
    assert.equal(bridge.snapshot().activity.emergencyStopped, true);
    assert.equal(bridge.snapshot().escapeRegistered, false);
    assert.equal(guard.activeMode(), null);

    // Non-2xx returns false so caller can fall back cleanly.
    stopStatus = 503;
    assert.equal(await bridge.emergencyStop("Stopped from desktop tray"), false);

    // Regression: main.ts must not instantiate redundant ComputerUseHostFeed WS.
    const mainSource = readFileSync(new URL("../main.ts", import.meta.url), "utf8");
    assert.equal(mainSource.includes("new ComputerUseHostFeed"), false, "main.ts must not construct ComputerUseHostFeed");
    assert.equal(mainSource.includes("cuaSafetyBridge.emergencyStop"), true, "main.ts must route tray stop via cuaSafetyBridge");

    bridge.dispose();
  });

  it("W9 P2-4: emergencyStop aborts hung loopback HTTP POST within bounded timeout and returns false so WS fallback runs", async () => {
    const ndjson = makeControllableNdjsonStream();
    let capturedSignal: AbortSignal | null | undefined;
    let sawAbort = false;
    const fakeFetch: typeof globalThis.fetch = async (input, init) => {
      const url = new URL(typeof input === "string" ? input : input.toString());
      if (url.pathname === "/lifecycle/cua/events") return new Response(ndjson.stream, { status: 200 });
      if (url.pathname === "/lifecycle/cua/emergency-stop") {
        capturedSignal = init?.signal;
        return new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener("abort", () => {
            sawAbort = true;
            reject(new DOMException("The operation was aborted.", "AbortError"));
          });
        });
      }
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    };
    const bridge = createCuaSafetyBridge({
      powerMonitor: makeFakePowerMonitor(), globalShortcut: makeFakeGlobalShortcut(), powerGuard: makeFakePowerGuard().guard,
      fetch: fakeFetch, platform: "darwin", postTimeoutMs: 25,
    });
    bridge.updateHost({ port: 3873, token: "tok-hang" });
    await flushMicrotasks();
    const result = await Promise.race([
      bridge.emergencyStop("Stopped from desktop tray"),
      new Promise<"HUNG">((resolve) => setTimeout(() => resolve("HUNG"), 250)),
    ]);
    assert.equal(result, false, "emergencyStop must abort hung POST and return false instead of blocking forever");
    assert.ok(capturedSignal, "postTo must pass an AbortSignal to fetchFn");
    assert.equal(capturedSignal.aborted, true, "AbortSignal must be aborted on timeout");
    assert.equal(sawAbort, true, "fetchFn must observe abort signal");
    bridge.dispose();
  });
});
