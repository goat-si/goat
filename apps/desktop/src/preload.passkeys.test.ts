import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import { IPC_CHANNELS } from "./ipcChannels.ts";
import type { DesktopPasskeyStateSnapshot } from "./passkeys/types.ts";
import { preloadRequire } from "./testing/preloadRequire.ts";

interface ExposedPasskeysBridge {
  readonly passkeys?: {
    readonly getStatus?: () => Promise<DesktopPasskeyStateSnapshot>;
    readonly cancel?: (requestId?: string) => Promise<{ readonly cancelled: boolean }>;
    readonly onState?: (listener: (state: DesktopPasskeyStateSnapshot) => void) => () => void;
  };
}

function loadPreload(build: { commit: string; branch: string; builtAt: string | null; dirty: boolean } | null) {
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const invokes: Array<{ readonly channel: string; readonly args: readonly unknown[] }> = [];
  const exposed: Record<string, unknown> = {};

  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build }),
    send: () => undefined,
    invoke: (channel: string, ...args: unknown[]) => {
      invokes.push({ channel, args });
      return Promise.resolve({ ok: true, channel, args });
    },
    on: (name: string, fn: (event: unknown, payload: unknown) => void) => {
      listeners.set(name, fn);
    },
    removeListener: (name: string, fn: unknown) => {
      if (listeners.get(name) === fn) listeners.delete(name);
    },
  };

  const source = readFileSync(new URL("./preload.cts", import.meta.url), "utf8");
  runInNewContext(stripTypeScriptTypes(source, { mode: "strip" }), {
    require: preloadRequire(() => ({
      ipcRenderer,
      contextBridge: {
        exposeInMainWorld: (name: string, value: unknown) => {
          exposed[name] = value;
        },
      },
      webFrame: { getZoomFactor: () => 1 },
      webUtils: {},
    })),
    process,
    Date,
  });

  return {
    desktop: exposed["goat2Desktop"] as ExposedPasskeysBridge,
    invokes,
    listeners,
  };
}

describe("preload desktop passkeys bridge", () => {
  it("exposes passkey bridge methods on trusted pages and invokes the exact IPC channels", async () => {
    const { desktop, invokes } = loadPreload({
      commit: "abc123",
      branch: "goat2",
      builtAt: null,
      dirty: false,
    });

    assert.equal(typeof desktop.passkeys?.getStatus, "function");
    assert.equal(typeof desktop.passkeys?.cancel, "function");
    assert.equal(typeof desktop.passkeys?.onState, "function");

    await desktop.passkeys?.getStatus?.();
    await desktop.passkeys?.cancel?.();
    await desktop.passkeys?.cancel?.("req-42");

    assert.deepEqual(structuredClone(invokes), [
      { channel: IPC_CHANNELS.PASSKEY_GET_STATUS, args: [] },
      { channel: IPC_CHANNELS.PASSKEY_CANCEL, args: [] },
      { channel: IPC_CHANNELS.PASSKEY_CANCEL, args: [{ requestId: "req-42" }] },
    ]);
  });

  it("validates onState payloads strictly and unsubscribes idempotently", () => {
    const { desktop, listeners } = loadPreload({
      commit: "abc123",
      branch: "goat2",
      builtAt: null,
      dirty: false,
    });

    const received: DesktopPasskeyStateSnapshot[] = [];
    const unsubscribe = desktop.passkeys?.onState?.((state) => received.push(state));
    assert.equal(typeof unsubscribe, "function");

    const emit = (payload: unknown) => listeners.get(IPC_CHANNELS.PASSKEY_STATE)?.({}, payload);
    const validIdle: DesktopPasskeyStateSnapshot = {
      status: {
        available: true,
        platform: "mac_os",
        supportsAssertion: true,
        supportsRegistration: true,
        requiresUserPresence: true,
        unavailableReason: null,
      },
      activePrompt: null,
    };
    const validActive: DesktopPasskeyStateSnapshot = {
      ...validIdle,
      activePrompt: {
        requestId: "req-1",
        operation: "assert",
        rpId: "example.com",
        origin: "https://app.example.com",
        phase: "pending_presence",
        requiresUserPresence: true,
        startedAt: "2026-12-02T00:00:00Z",
        settledAt: null,
        detail: null,
      },
    };

    emit(validIdle);
    emit(validActive);
    // Malformed payloads must be silently ignored
    emit(null);
    emit("bad");
    emit({ status: { available: "yes" }, activePrompt: null });
    emit({ status: { ...validIdle.status, platform: "solaris" }, activePrompt: null });
    emit({
      status: validIdle.status,
      activePrompt: { ...validActive.activePrompt, phase: "unknown_phase" },
    });

    assert.equal(received.length, 2);
    assert.equal(received[0]?.activePrompt, null);
    assert.equal(received[1]?.activePrompt?.phase, "pending_presence");

    unsubscribe?.();
    unsubscribe?.();
    assert.equal(listeners.has(IPC_CHANNELS.PASSKEY_STATE), false);
    emit(validIdle);
    assert.equal(received.length, 2);
  });

  it("withholds passkeys bridge from untrusted pages", () => {
    const { desktop } = loadPreload(null);
    assert.equal(desktop.passkeys, undefined);
  });
});
