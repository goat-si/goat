import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import { IPC_CHANNELS } from "./ipcChannels.ts";
import { initialState, type DesktopUpdateState } from "./updates/updateMachine.ts";
import { preloadRequire } from "./testing/preloadRequire.ts";

interface ExposedUpdatesBridge {
  readonly getUpdateState?: () => Promise<DesktopUpdateState>;
  readonly setUpdateChannel?: (channel: string) => Promise<DesktopUpdateState>;
  readonly setInstallPolicy?: (policy: string) => Promise<DesktopUpdateState>;
  readonly checkForUpdate?: () => Promise<{ checked: boolean; state: DesktopUpdateState }>;
  readonly downloadUpdate?: () => Promise<unknown>;
  readonly installUpdate?: () => Promise<unknown>;
  readonly restartHostCore?: (force: boolean) => Promise<unknown>;
  readonly confirmUpdateWorkspace?: () => Promise<boolean>;
  readonly onUpdateState?: (listener: (state: DesktopUpdateState) => void) => () => void;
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
    desktop: exposed["goat2Desktop"] as ExposedUpdatesBridge,
    invokes,
    listeners,
  };
}

describe("preload desktop updater bridge", () => {
  it("exposes all updater methods on trusted pages and invokes the exact IPC channels", async () => {
    const { desktop, invokes } = loadPreload({
      commit: "abc123",
      branch: "goat2",
      builtAt: null,
      dirty: false,
    });

    assert.equal(typeof desktop.getUpdateState, "function");
    assert.equal(typeof desktop.setUpdateChannel, "function");
    assert.equal(typeof desktop.setInstallPolicy, "function");
    assert.equal(typeof desktop.checkForUpdate, "function");
    assert.equal(typeof desktop.downloadUpdate, "function");
    assert.equal(typeof desktop.installUpdate, "function");
    assert.equal(typeof desktop.confirmUpdateWorkspace, "function");
    assert.equal(typeof desktop.onUpdateState, "function");

    await desktop.getUpdateState?.();
    await desktop.setUpdateChannel?.("nightly");
    await desktop.setInstallPolicy?.("install-on-quit");
    await desktop.checkForUpdate?.();
    await desktop.downloadUpdate?.();
    await desktop.installUpdate?.();
    await desktop.confirmUpdateWorkspace?.();

    assert.deepEqual(invokes, [
      { channel: IPC_CHANNELS.UPDATE_GET_STATE, args: [] },
      { channel: IPC_CHANNELS.UPDATE_SET_CHANNEL, args: ["nightly"] },
      { channel: IPC_CHANNELS.UPDATE_SET_INSTALL_POLICY, args: ["install-on-quit"] },
      { channel: IPC_CHANNELS.UPDATE_CHECK, args: [] },
      { channel: IPC_CHANNELS.UPDATE_DOWNLOAD, args: [] },
      { channel: IPC_CHANNELS.UPDATE_INSTALL, args: [] },
      { channel: IPC_CHANNELS.UPDATE_CONFIRM_WORKSPACE, args: [] },
    ]);
  });

  it("validates onUpdateState payloads strictly and unsubscribes cleanly", () => {
    const { desktop, listeners } = loadPreload({
      commit: "abc123",
      branch: "goat2",
      builtAt: null,
      dirty: false,
    });

    const received: DesktopUpdateState[] = [];
    const unsubscribe = desktop.onUpdateState?.((state) => received.push(state));
    assert.equal(typeof unsubscribe, "function");

    const emit = (payload: unknown) => listeners.get(IPC_CHANNELS.UPDATE_STATE)?.({}, payload);
    const valid = initialState("1.0.0", "latest");
    const validDownloaded: DesktopUpdateState = {
      ...valid,
      status: "downloaded",
      availableVersion: "1.1.0",
      downloadedVersion: "1.1.0",
      downloadPercent: 100,
      pendingUpdate: { version: "1.1.0", channel: "latest", downloadedAt: "2026-12-01T00:00:00Z" },
    };

    emit(valid);
    emit({ ...valid, status: "checking", checkedAt: "2026-12-01T00:00:00Z" });
    emit({
      ...valid,
      status: "available",
      availableVersion: "1.1.0",
      releaseNotes: [{ version: "1.1.0", items: ["Fix updater"], totalItems: 1 }],
    });
    emit({ ...valid, status: "downloading", availableVersion: "1.1.0", downloadPercent: 42 });
    emit(validDownloaded);
    emit({ ...valid, status: "up-to-date", checkedAt: "2026-12-01T00:01:00Z" });
    emit({ ...valid, status: "error", message: "Offline", errorContext: "check", canRetry: true });

    // Malformed payloads must be rejected silently
    emit(null);
    emit("string");
    emit([]);
    emit({ ...valid, status: "bogus" });
    emit({ ...valid, channel: "beta" });
    emit({ ...valid, downloadPercent: 150 });
    emit({ ...valid, downloadPercent: Number.NaN });
    emit({ ...valid, releaseNotes: "not-array" });
    emit({ ...valid, releaseNotes: [{ version: 123, items: [], totalItems: 0 }] });
    emit({ ...valid, releaseNotes: [{ version: "1.1.0", items: [42], totalItems: 1 }] });
    emit({ ...valid, pendingUpdate: { version: 123, channel: "latest", downloadedAt: "now" } });

    assert.deepEqual(
      received.map((entry) => entry.status),
      ["idle", "checking", "available", "downloading", "downloaded", "up-to-date", "error"],
    );

    // Idempotent unsubscribe removes listener and ignores subsequent emissions
    unsubscribe?.();
    unsubscribe?.();
    assert.equal(listeners.has(IPC_CHANNELS.UPDATE_STATE), false);
    emit(valid);
    assert.equal(received.length, 7);
  });

  it("passes the installer's and the update helper's reason for a failed install, and drops malformed ones", () => {
    const { desktop, listeners } = loadPreload({ commit: "abc123", branch: "goat2", builtAt: null, dirty: false });
    const received: DesktopUpdateState[] = [];
    desktop.onUpdateState?.((state) => received.push(state));
    const emit = (lastInstallFailure: unknown) =>
      listeners.get(IPC_CHANNELS.UPDATE_STATE)?.({}, { ...initialState("1.0.0", "latest"), notAppliedVersion: "1.1.0", lastInstallFailure });
    emit({ version: "1.1.0", installerExitCode: 6, folder: "C:\\P\\GOAT 2.update-new" });
    emit({ version: "1.1.0", installerExitCode: null, folder: null, helperExitCode: 2, reason: "blocked", blocker: "goat2-host (pid 4242)" });
    emit({ version: "1.1.0", installerExitCode: null, folder: null, helperExitCode: 9, reason: "helper-error", detail: "Access is denied." });
    emit({ version: "1.1.0", installerExitCode: "6", folder: null });
    emit({ version: "1.1.0", installerExitCode: null, folder: null, helperExitCode: 2.5 });
    emit({ version: "1.1.0", installerExitCode: null, folder: null, helperExitCode: 2, blocker: 42 });
    assert.deepEqual(
      received.map((state) => state.lastInstallFailure?.helperExitCode ?? state.lastInstallFailure?.installerExitCode),
      [6, 2, 9],
    );
  });

  it("withholds all updater methods from untrusted pages", () => {
    const { desktop } = loadPreload(null);
    assert.equal(desktop.getUpdateState, undefined);
    assert.equal(desktop.setUpdateChannel, undefined);
    assert.equal(desktop.setInstallPolicy, undefined);
    assert.equal(desktop.checkForUpdate, undefined);
    assert.equal(desktop.downloadUpdate, undefined);
    assert.equal(desktop.installUpdate, undefined);
    assert.equal(desktop.onUpdateState, undefined);
  });

  it("passes the host core state, the app-only choice and Restart host now", async () => {
    const { desktop, invokes, listeners } = loadPreload({ commit: "abc123", branch: "goat2", builtAt: null, dirty: false });
    const received: DesktopUpdateState[] = [];
    desktop.onUpdateState?.((state) => received.push(state));
    const push = (state: unknown) => listeners.get(IPC_CHANNELS.UPDATE_STATE)?.({}, state);
    const hostCore = { runningVersion: "v1.0.0", shippedVersion: "v1.1.0", replaceQueued: true, busyThreads: null };
    const base = initialState("1.1.0", "latest");
    const restart = { attemptId: "a", startedAtMs: 1, deadlineMs: 2, activeWorkCount: 2, preStaged: true, uiOnlyAvailable: true };
    push({ ...base, hostCore, restart });
    push({ ...base, hostCore: null });
    push({ ...base, hostCore: { ...hostCore, busyThreads: 3 } });
    assert.equal(received.length, 3);
    for (const bad of [{ ...hostCore, busyThreads: -1 }, { ...hostCore, shippedVersion: 1 }, { ...hostCore, replaceQueued: "yes" }, "stale"]) push({ ...base, hostCore: bad });
    push({ ...base, restart: { ...restart, uiOnlyAvailable: "yes" } });
    assert.equal(received.length, 3, "malformed payloads never reach the page");
    await desktop.restartHostCore?.(true);
    assert.deepEqual(JSON.parse(JSON.stringify(invokes.at(-1))), { channel: IPC_CHANNELS.UPDATE_RESTART_HOST, args: [{ force: true }] });
  });
});
