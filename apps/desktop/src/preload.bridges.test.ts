import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import { IPC_CHANNELS } from "./ipcChannels.ts";
import { initialState, type DesktopUpdateState } from "./updates/updateMachine.ts";
import { preloadRequire } from "./testing/preloadRequire.ts";
import type { DesktopPasskeyStateSnapshot } from "./passkeys/types.ts";
import type { DesktopPreviewBridge, DesktopPreviewDownloadRecord } from "./preview/previewContracts.ts";
import { MENU_ACTION_CHANNEL } from "./preview/channels.ts";
import type { DesktopLoginItemState } from "./settings/loginItemSettings.ts";

interface ExposedPasskeysBridge {
  readonly passkeys?: {
    readonly getStatus?: () => Promise<DesktopPasskeyStateSnapshot>;
    readonly cancel?: (requestId?: string) => Promise<{ readonly cancelled: boolean }>;
    readonly onState?: (listener: (state: DesktopPasskeyStateSnapshot) => void) => () => void;
  };
}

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

interface ThreadPopoutsBridge {
  open(request: unknown): Promise<unknown>;
  close(ref: unknown): Promise<unknown>;
  dock(ref: unknown): Promise<unknown>;
  list(): Promise<unknown>;
  onClosed(listener: (ref: unknown) => void): () => void;
}


interface DesktopBridge extends ExposedUpdatesBridge, ExposedPasskeysBridge {
  readonly preview?: DesktopPreviewBridge;
  readonly threadPopouts?: ThreadPopoutsBridge;
  onDeepLink(listener: (link: unknown) => void): () => void;
  onMenuAction(listener: (action: string) => void): () => void;
  getWindowZoomFactor(): number;
  setTrayMenu(menu: import("./tray/trayMenuPayload.ts").TrayMenuPayload): void;
  setUiStrings(payload: { locale: string; strings: Record<string, string> }): void;
  onTrayAction(listener: (action: unknown) => void): () => void;
  openPermissionGuide(pane: string, target: unknown): Promise<boolean>;
  openSystemSettings(pane: string, target: unknown): Promise<boolean>;
  getLoginItemState(): Promise<DesktopLoginItemState>;
  setLoginItemEnabled(value: unknown): Promise<DesktopLoginItemState>;
  getChromiumSandboxStatus(): Promise<unknown>;
  openExternal(url: string): Promise<boolean>;
}

const source = stripTypeScriptTypes(readFileSync(new URL("./preload.cts", import.meta.url), "utf8"));
const BUILD = { commit: "abc123", branch: "goat2", builtAt: null, dirty: false };

function loadPreload(build: typeof BUILD | null = BUILD, getZoomFactor = () => 1) {
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const invokes: Array<{ channel: string; args: unknown[] }> = [];
  const sent: Array<{ channel: string; payload: unknown }> = [];
  const exposed: Record<string, unknown> = {};
  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build }),
    send: (channel: string, payload: unknown) => { sent.push({ channel, payload }); },
    invoke: async (channel: string, ...args: unknown[]) => {
      invokes.push({ channel, args });
      return true;
    },
    on: (name: string, fn: (event: unknown, payload: unknown) => void) => { listeners.set(name, fn); },
    removeListener: (name: string, fn: unknown) => {
      if (listeners.get(name) === fn) listeners.delete(name);
    },
  };
  runInNewContext(source, {
    require: preloadRequire(() => ({
      ipcRenderer,
      contextBridge: { exposeInMainWorld: (name: string, value: unknown) => { exposed[name] = value; } },
      webFrame: { getZoomFactor },
      webUtils: {},
    })),
    process,
    Date,
  });
  return { desktop: exposed["goat2Desktop"] as DesktopBridge, invokes, listeners, sent };
}

describe("preload desktop updater bridge", () => {
  it("exposes all updater methods on trusted pages and invokes the exact IPC channels", async () => {
    const { desktop, invokes } = loadPreload();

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
    const { desktop, listeners } = loadPreload();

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
    const { desktop, listeners } = loadPreload();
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
    assert.equal(desktop.restartHostCore, undefined);
    assert.equal(desktop.confirmUpdateWorkspace, undefined);
  });

  it("passes the host core state, the app-only choice and Restart host now", async () => {
    const { desktop, invokes, listeners } = loadPreload();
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

describe("preload desktop passkeys bridge", () => {
  it("exposes passkey bridge methods on trusted pages and invokes the exact IPC channels", async () => {
    const { desktop, invokes } = loadPreload();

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
    const { desktop, listeners } = loadPreload();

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

describe("preload preview bridges", () => {
  it("exposes session config/clear and downloads bridges on trusted pages while preserving native desktop.passkeys", async () => {
    const { desktop, invokes, listeners } = loadPreload();

    const preview = desktop.preview;
    assert.ok(preview, "expected preview bridge on trusted page");
    assert.ok(desktop.passkeys, "expected native desktop.passkeys bridge to remain intact");

    await preview.getPreviewConfig("local", "work", { incognito: true });
    await preview.clearCookies({ environmentId: "local", profileId: "work" });
    await preview.clearCache({ environmentId: "local", incognito: true });
    await preview.downloads.list();
    await preview.downloads.cancel("dl_1");
    await preview.setColorScheme("tab_1", "dark");

    assert.deepEqual(structuredClone(invokes), [
      {
        channel: "desktop:preview-get-config",
        args: [{ environmentId: "local", profileId: "work", incognito: true }],
      },
      {
        channel: "desktop:preview-clear-cookies",
        args: [{ environmentId: "local", profileId: "work" }],
      },
      {
        channel: "desktop:preview-clear-cache",
        args: [{ environmentId: "local", incognito: true }],
      },
      {
        channel: "desktop:preview-downloads-list",
        args: [],
      },
      {
        channel: "desktop:preview-download-cancel",
        args: [{ downloadId: "dl_1" }],
      },
      {
        channel: "desktop:preview-set-color-scheme",
        args: [{ tabId: "tab_1", colorScheme: "dark" }],
      },
    ]);

    const updates: DesktopPreviewDownloadRecord[] = [];
    const unsubscribe = preview.downloads.onUpdate((record) => updates.push(record));
    const emit = listeners.get("desktop:preview-download-update");
    assert.ok(emit, "expected download update listener");
    emit({}, null);
    emit({}, "bad");
    const sample: DesktopPreviewDownloadRecord = {
      id: "dl_1",
      url: "https://localhost:3000/file.zip",
      filename: "file.zip",
      mimeType: "application/zip",
      savePath: "/tmp/file.zip",
      totalBytes: 100,
      receivedBytes: 50,
      state: "progressing",
      startedAt: 10,
      completedAt: null,
      webContentsId: 42,
    };
    emit({}, sample);
    assert.deepEqual(updates, [sample]);

    unsubscribe();
    assert.equal(listeners.has("desktop:preview-download-update"), false);
  });

  it("withholds preview bridge from untrusted pages", () => {
    const { desktop } = loadPreload(null);
    assert.equal(desktop.preview, undefined);
  });
});

describe("preload deep links", () => {
  it("hands the page thread and settings links, and nothing malformed", () => {
    const { desktop, listeners, sent } = loadPreload();
    const heard: unknown[] = [];
    desktop.onDeepLink((event) => heard.push(event));
    assert.ok(sent.some(({ channel }) => channel === "goat2:deep-link-ready"));
    const deliver = listeners.get("goat2:deep-link");
    assert.ok(deliver !== undefined);
    deliver({}, { kind: "thread", threadId: "t-1", url: "goat-thread://v1/t-1" });
    deliver({}, { kind: "settings", path: "/settings/providers", url: "goat2-nightly://settings/providers" });
    deliver({}, { kind: "settings", path: "/elsewhere", url: "goat2-nightly://settings" });
    deliver({}, { kind: "settings", path: 7, url: "goat2-nightly://settings" });
    deliver({}, { kind: "app", url: "goat2-nightly://app/" });
    assert.deepEqual(structuredClone(heard), [
      { kind: "thread", threadId: "t-1", url: "goat-thread://v1/t-1" },
      { kind: "settings", path: "/settings/providers", url: "goat2-nightly://settings/providers" },
    ]);
  });
});

describe("preload thread popouts", () => {
  it("gives a page main trusts open, close, dock and list on the thread popout channels", async () => {
    const { desktop, invokes } = loadPreload();
    const popouts = desktop.threadPopouts;
    assert.ok(popouts !== undefined && Object.isFrozen(popouts));
    const ref = { threadId: "t-1", machineId: "node-b" };
    await popouts.open({ ...ref, bounds: { width: 600, height: 700 } });
    await popouts.close(ref);
    await popouts.dock(ref);
    await popouts.list();
    assert.deepEqual(structuredClone(invokes), [
      { channel: "goat2:thread-popout-open", args: [{ ...ref, bounds: { width: 600, height: 700 } }] },
      { channel: "goat2:thread-popout-close", args: [ref] },
      { channel: "goat2:thread-popout-close", args: [{ ...ref, dock: true }] },
      { channel: "goat2:thread-popout-list", args: [] },
    ]);
  });

  it("hands the page the tab a popout sent with its thread, and only as text", async () => {
    const { desktop, listeners, invokes } = loadPreload();
    await desktop.threadPopouts?.dock({ threadId: "t-1", machineId: null, keepOpen: true, panelTab: "{}" });
    assert.deepEqual(structuredClone(invokes), [{ channel: "goat2:thread-popout-close", args: [{ threadId: "t-1", machineId: null, keepOpen: true, panelTab: "{}", dock: true }] }]);
    const heard: unknown[] = [];
    desktop.onDeepLink((link) => heard.push(link));
    const link = { kind: "thread", threadId: "t-1", url: "goat-thread://v1/t-1" };
    listeners.get("goat2:deep-link")?.({}, { ...link, panelTab: "{}" });
    listeners.get("goat2:deep-link")?.({}, { ...link, panelTab: { id: "x" } });
    assert.deepEqual(structuredClone(heard), [{ ...link, panelTab: "{}" }, link]);
  });

  it("tells the page which popout closed until it stops listening", () => {
    const { desktop, listeners } = loadPreload();
    const heard: unknown[] = [];
    const stop = desktop.threadPopouts?.onClosed((ref) => heard.push(ref));
    listeners.get("goat2:thread-popout-closed")?.({}, { threadId: "t-1", machineId: null });
    stop?.();
    assert.equal(listeners.has("goat2:thread-popout-closed"), false);
    assert.deepEqual(structuredClone(heard), [{ threadId: "t-1", machineId: null }]);
  });

  it("gives a page main does not trust no popout bridge", () => {
    const { desktop } = loadPreload(null);
    assert.equal(desktop.threadPopouts, undefined);
  });
});

it("exposes onMenuAction on MENU_ACTION_CHANNEL with string validation and clean unsubscribe", () => {
  const { desktop, listeners } = loadPreload();
  const received: string[] = [];
  const off = desktop.onMenuAction((action) => received.push(action));
  const emit = (payload: unknown) => listeners.get(MENU_ACTION_CHANNEL)?.({}, payload);

  emit("preview.focusUrl");
  emit("rightPanel.new");
  emit(42);
  emit(null);
  emit({ action: "ignored" });
  assert.deepEqual(received, ["preview.focusUrl", "rightPanel.new"]);

  off();
  emit("preview.zoomIn");
  assert.deepEqual(received, ["preview.focusUrl", "rightPanel.new"]);
  assert.equal(listeners.has(MENU_ACTION_CHANNEL), false);
});

it("reads the live zoom and forwards native menu state on distinct channels", () => {
  let zoom = 1.25;
  const { desktop, sent } = loadPreload(BUILD, () => zoom);
  assert.equal(desktop.getWindowZoomFactor(), 1.25);
  zoom = 1.5;
  assert.equal(desktop.getWindowZoomFactor(), 1.5);
  const menu = { needsYou: 1, running: 0, recentThreads: [], computerUse: { threadCount: 1 } };
  const strings = { locale: "ko", strings: { file: "파일" } };
  desktop.setTrayMenu(menu);
  desktop.setUiStrings(strings);
  assert.deepEqual(sent, [
    { channel: "goat2:tray-menu", payload: menu },
    { channel: IPC_CHANNELS.UI_STRINGS, payload: strings },
  ]);
});

it("withholds onMenuAction and getWindowZoomFactor from untrusted pages", () => {
  const { desktop } = loadPreload(null);
  assert.equal(desktop.onMenuAction, undefined);
  assert.equal(desktop.getWindowZoomFactor, undefined);
});

it("refcounts permission listeners and announces readiness again after resubscription", () => {
  const { desktop, sent } = loadPreload();
  assert.ok(desktop.preview);
  const { permissions } = desktop.preview;
  const active = (value: boolean) => ({ channel: "desktop:preview-permission-dock-ready", payload: { active: value } });
  assert.deepEqual(sent, []);
  const first = permissions.onRequest(() => undefined);
  const second = permissions.onRequest(() => undefined);
  first();
  first();
  assert.deepEqual(structuredClone(sent), [active(true)]);
  second();
  assert.deepEqual(structuredClone(sent), [active(true), active(false)]);
  permissions.onRequest(() => undefined)();
  assert.deepEqual(structuredClone(sent), [active(true), active(false), active(true), active(false)]);
});

it("rejects a mixed permission target before it reaches main", async () => {
  const { desktop, invokes } = loadPreload();
  assert.equal(await desktop.openPermissionGuide("screen-recording", { self: true }), true);
  assert.equal(await desktop.openSystemSettings("accessibility", { self: true }), true);
  assert.equal(await desktop.openPermissionGuide("screen-recording", { self: true, bundlePath: "/Applications/X.app" }), false);
  assert.equal(await desktop.openPermissionGuide("screen-recording", { self: false }), false);
  assert.deepEqual(structuredClone(invokes), [
    { channel: "goat2:open-permission-guide", args: ["screen-recording", { self: true }] },
    { channel: "goat2:open-system-settings", args: ["accessibility", { self: true }] },
  ]);
});

it("gates login item and sandbox methods on trust and validates writes before IPC", async () => {
  const { desktop, invokes } = loadPreload();
  await desktop.getLoginItemState();
  await desktop.setLoginItemEnabled(true);
  const invalid = await desktop.setLoginItemEnabled("yes");
  assert.equal(invalid.ok, false);
  assert.equal(invalid.errorCode, "invalid_input");
  await desktop.getChromiumSandboxStatus();
  assert.deepEqual(invokes, [
    { channel: "goat2:login-item-get-state", args: [] },
    { channel: "goat2:login-item-set-enabled", args: [true] },
    { channel: "goat2:chromium-sandbox-get-status", args: [] },
  ]);
  const page = loadPreload(null).desktop;
  assert.equal("getChromiumSandboxStatus" in page, false);
  assert.equal(page.getLoginItemState, undefined);
  assert.equal(page.setLoginItemEnabled, undefined);
});

it("preserves an external URL on its way to main", async () => {
  const { desktop, invokes } = loadPreload(null);
  const url = "https://auth.trygoat.ai/device?code=8HZE-9X0V";
  assert.equal(await desktop.openExternal(url), true);
  assert.deepEqual(invokes, [{ channel: "goat2:open-external", args: [url] }]);
});

it("drops malformed tray actions and stops delivery after unsubscribe", () => {
  const { desktop, listeners } = loadPreload();
  const received: unknown[] = [];
  const off = desktop.onTrayAction((action) => received.push(action));
  const emit = (value: unknown) => listeners.get("goat2:tray-action")?.({}, value);
  const valid = [
    { kind: "inbox" },
    { kind: "new-thread" },
    { kind: "stop-all-computer-use" },
    { kind: "open-thread", threadId: "one" },
    { kind: "open-bot", botId: "main", threadId: "t-main" },
  ];
  for (const action of valid) emit(action);
  emit({ kind: "open-thread", threadId: "" });
  emit({ kind: "open-bot", botId: "", threadId: "t-main" });
  emit({ kind: "open-bot", botId: "main", threadId: "" });
  emit({ kind: "unknown" });
  emit(null);
  off();
  emit({ kind: "inbox" });
  assert.deepEqual(structuredClone(received), valid);
});
