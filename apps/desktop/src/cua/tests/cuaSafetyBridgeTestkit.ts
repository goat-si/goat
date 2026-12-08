// Fakes shared by the cuaSafetyBridge tests.
import assert from "node:assert/strict";
import type { CuaActivityState, GlobalShortcutLike } from "../cuaSafetyBridge.ts";
import { DesktopPowerGuard } from "../../app/DesktopPowerGuard.ts";

export function makeFakePowerMonitor(idleState = "active") {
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

export function makeFakeGlobalShortcut() {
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

export function makeFakePowerGuard() {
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

export function makeControllableNdjsonStream() {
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

export interface RecordedPost {
  readonly path: string;
  readonly auth: string | null;
  readonly body: unknown;
}

export async function flushMicrotasks(): Promise<void> {
  for (let i = 0; i < 8; i++) {
    await new Promise<void>((resolve) => setImmediate(resolve));
  }
}
