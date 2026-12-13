import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import * as NodeFS from "node:fs/promises";
import { stripTypeScriptTypes } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";

import { IPC_CHANNELS } from "../ipcChannels.ts";
import {
  DEFAULT_SNAPSHOT_SHORTCUT,
  MacSnapShotError,
  UNSUPPORTED_PLATFORM_REASON,
  installMacSnapShotIpc,
  normalizeScreenRecordingAccessStatus,
  parseMacSnapShotOptions,
  readSnapShotSettings,
  type DesktopSnapShotEvent,
  type DesktopSnapShotSettingsPatch,
  type DesktopSnapShotState,
  type GlobalShortcutApi,
  type MacSnapShotIpcEvent,
  type MacSnapShotIpcMain,
  type MacSnapShotIpcResult,
  type MacSnapShotOptions,
  type SnapShotBroadcastTarget,
} from "./index.ts";
import { preloadRequire } from "../testing/preloadRequire.ts";

const VALID_PNG = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d]);

function createFakeIpcMain() {
  const handlers = new Map<string, (event: MacSnapShotIpcEvent, ...args: unknown[]) => unknown>();
  const ipcMain: MacSnapShotIpcMain = {
    handle(channel, listener) {
      handlers.set(channel, listener);
    },
    removeHandler(channel) {
      handlers.delete(channel);
    },
  };
  return { ipcMain, handlers };
}

function loadPreload(build: { commit: string; branch: string; builtAt: string | null; dirty: boolean } | null) {
  const invokes: Array<{ readonly channel: string; readonly args: readonly unknown[] }> = [];
  const listeners = new Map<string, Set<(...args: unknown[]) => void>>();
  const exposed: Record<string, unknown> = {};

  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build }),
    send: () => undefined,
    invoke: (channel: string, ...args: unknown[]) => {
      invokes.push({ channel, args });
      return Promise.resolve({ ok: true, channel, args });
    },
    on: (channel: string, listener: (...args: unknown[]) => void) => {
      const set = listeners.get(channel) ?? new Set();
      set.add(listener);
      listeners.set(channel, set);
    },
    removeListener: (channel: string, listener: (...args: unknown[]) => void) => {
      listeners.get(channel)?.delete(listener);
    },
  };

  const source = readFileSync(new URL("../preload.cts", import.meta.url), "utf8");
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
    desktop: exposed["goat2Desktop"] as {
      readonly captureMacSnapShot?: (options: MacSnapShotOptions) => Promise<MacSnapShotIpcResult>;
      readonly getSnapShotState?: () => Promise<DesktopSnapShotState>;
      readonly updateSnapShotSettings?: (patch: DesktopSnapShotSettingsPatch) => Promise<DesktopSnapShotState>;
      readonly onSnapShotEvent?: (listener: (event: DesktopSnapShotEvent) => void) => () => void;
    },
    invokes,
    emit(channel: string, payload: unknown) {
      for (const listener of listeners.get(channel) ?? []) {
        listener({}, payload);
      }
    },
    listenerCount(channel: string) {
      return listeners.get(channel)?.size ?? 0;
    },
  };
}

describe("MacSnapShot IPC handler & preload bridge", () => {
  it("normalizes unknown Screen Recording statuses safely", () => {
    assert.equal(normalizeScreenRecordingAccessStatus("granted"), "granted");
    assert.equal(normalizeScreenRecordingAccessStatus("denied"), "denied");
    assert.equal(normalizeScreenRecordingAccessStatus("restricted"), "restricted");
    assert.equal(normalizeScreenRecordingAccessStatus("not-determined"), "not-determined");
    assert.equal(normalizeScreenRecordingAccessStatus("unexpected"), "unknown");
    assert.equal(normalizeScreenRecordingAccessStatus(null), "unknown");
  });

  it("defensively validates incoming MacSnapShotOptions", () => {
    assert.equal(parseMacSnapShotOptions(null).ok, false);
    assert.equal(parseMacSnapShotOptions([]).ok, false);
    assert.equal(parseMacSnapShotOptions({ mode: "bogus" }).ok, false);
    assert.equal(parseMacSnapShotOptions({ mode: "display", timeoutMs: 0 }).ok, false);
    assert.equal(parseMacSnapShotOptions({ mode: "display", timeoutMs: -5 }).ok, false);
    assert.equal(parseMacSnapShotOptions({ mode: "display", timeoutMs: Number.POSITIVE_INFINITY }).ok, false);
    assert.equal(parseMacSnapShotOptions({ mode: "interactive", timeoutMs: 60_001 }).ok, false);
    assert.equal(parseMacSnapShotOptions({ mode: "interactive", timeoutMs: 60_000 }).ok, true);
    assert.equal(parseMacSnapShotOptions({ mode: "display", displayIndex: 0 }).ok, false);
    assert.equal(parseMacSnapShotOptions({ mode: "window", windowId: -1 }).ok, false);
    assert.equal(parseMacSnapShotOptions({ mode: "rect" }).ok, false);
    assert.equal(parseMacSnapShotOptions({ mode: "rect", rect: { x: 0, y: 0, width: 0.4, height: 10 } }).ok, false);
    assert.equal(parseMacSnapShotOptions({ mode: "display", extra: true }).ok, false);

    const valid = parseMacSnapShotOptions({
      mode: "rect",
      rect: { x: 1, y: 2, width: 100, height: 50 },
      includeShadow: false,
      timeoutMs: 5_000,
    });
    assert.equal(valid.ok, true);
    if (valid.ok) {
      assert.deepEqual(valid.options, {
        mode: "rect",
        rect: { x: 1, y: 2, width: 100, height: 50 },
        includeShadow: false,
        timeoutMs: 5_000,
      });
    }
  });

  it("rejects untrusted senders before validating or capturing", async () => {
    const { ipcMain, handlers } = createFakeIpcMain();
    let tccCalled = false;
    const controller = installMacSnapShotIpc({
      ipcMain,
      isTrustedInvoke: () => false,
      deps: {
        platform: "darwin",
        checkScreenRecordingAccess: () => {
          tccCalled = true;
          return "granted";
        },
      },
    });

    const handler = handlers.get(IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE);
    assert.ok(handler !== undefined);
    await assert.rejects(
      () => Promise.resolve(handler({ sender: {}, senderFrame: null }, { mode: "display" })),
      /Untrusted IPC sender/,
    );
    assert.equal(tccCalled, false);

    controller.dispose();
    assert.equal(handlers.has(IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE), false);
  });

  it("returns structured INVALID_OPTIONS without invoking capture", async () => {
    const { ipcMain, handlers } = createFakeIpcMain();
    let captureCalled = false;
    installMacSnapShotIpc({
      ipcMain,
      isTrustedInvoke: () => true,
      deps: {
        platform: "darwin",
        checkScreenRecordingAccess: () => "granted",
      },
      capture: async () => {
        captureCalled = true;
        throw new Error("should not run");
      },
    });

    const handler = handlers.get(IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE)!;
    const res = (await handler({ sender: {}, senderFrame: {} }, { mode: "invalid" })) as MacSnapShotIpcResult;
    assert.equal(res.ok, false);
    if (!res.ok) {
      assert.equal(res.code, "INVALID_OPTIONS");
    }
    const overTimeout = (await handler(
      { sender: {}, senderFrame: {} },
      { mode: "interactive", timeoutMs: 60_001 },
    )) as MacSnapShotIpcResult;
    assert.equal(overTimeout.ok, false);
    if (!overTimeout.ok) {
      assert.equal(overTimeout.code, "INVALID_OPTIONS");
    }
    assert.equal(captureCalled, false);
  });

  it("refuses silent display, window, and rect modes on renderer IPC with MODE_NOT_ALLOWED", async () => {
    const { ipcMain, handlers } = createFakeIpcMain();
    let captureCalled = false;
    installMacSnapShotIpc({
      ipcMain,
      isTrustedInvoke: () => true,
      deps: {
        platform: "darwin",
        checkScreenRecordingAccess: () => "granted",
      },
      capture: async () => {
        captureCalled = true;
        throw new Error("silent capture must never run from renderer IPC");
      },
    });

    const handler = handlers.get(IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE)!;
    const silentRequests: ReadonlyArray<MacSnapShotOptions> = [
      { mode: "display", displayIndex: 1 },
      { mode: "window", windowId: 42 },
      { mode: "rect", rect: { x: 0, y: 0, width: 100, height: 100 } },
    ];
    for (const req of silentRequests) {
      const res = (await handler({ sender: {}, senderFrame: {} }, req)) as MacSnapShotIpcResult;
      assert.equal(res.ok, false);
      if (!res.ok) {
        assert.equal(res.code, "MODE_NOT_ALLOWED");
      }
    }
    assert.equal(captureCalled, false);
  });

  it("rejects overlapping concurrent captures with CAPTURE_BUSY and recovers after settle", async () => {
    const { ipcMain, handlers } = createFakeIpcMain();
    let captureCalls = 0;
    const firstGate = { release: () => {} };
    const firstEntered = new Promise<void>((resolve) => {
      installMacSnapShotIpc({
        ipcMain,
        isTrustedInvoke: () => true,
        deps: {
          platform: "darwin",
          checkScreenRecordingAccess: () => "granted",
        },
        capture: async (opts) => {
          captureCalls += 1;
          if (captureCalls === 1) {
            resolve();
            await new Promise<void>((done) => {
              firstGate.release = done;
            });
          }
          return {
            mimeType: "image/png",
            mode: opts.mode,
            byteLength: VALID_PNG.byteLength,
            bytes: VALID_PNG,
          };
        },
      });
    });

    const handler = handlers.get(IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE)!;
    const firstPromise = Promise.resolve(
      handler({ sender: {}, senderFrame: {} }, { mode: "interactive" }),
    ) as Promise<MacSnapShotIpcResult>;
    await firstEntered;

    const busyRes = (await handler(
      { sender: {}, senderFrame: {} },
      { mode: "interactive" },
    )) as MacSnapShotIpcResult;
    assert.equal(busyRes.ok, false);
    if (!busyRes.ok) {
      assert.equal(busyRes.code, "CAPTURE_BUSY");
    }
    assert.equal(captureCalls, 1);

    firstGate.release();
    const firstRes = await firstPromise;
    assert.equal(firstRes.ok, true);

    const nextRes = (await handler(
      { sender: {}, senderFrame: {} },
      { mode: "interactive" },
    )) as MacSnapShotIpcResult;
    assert.equal(nextRes.ok, true);
    assert.equal(captureCalls, 2);
  });

  it("round-trips valid interactive PNG capture over IPC as base64 and rejects invalid PNG output", async () => {
    const { ipcMain, handlers } = createFakeIpcMain();
    let payloadToWrite: Uint8Array = VALID_PNG;

    installMacSnapShotIpc({
      ipcMain,
      isTrustedInvoke: () => true,
      deps: {
        platform: "darwin",
        checkScreenRecordingAccess: () => "granted",
        execFile: async (_file, args) => {
          const outputPath = args[args.length - 1];
          assert.ok(outputPath !== undefined);
          await NodeFS.writeFile(outputPath, payloadToWrite);
          return { stdout: "", stderr: "" };
        },
      },
    });

    const handler = handlers.get(IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE)!;
    const okRes = (await handler(
      { sender: {}, senderFrame: {} },
      { mode: "interactive" },
    )) as MacSnapShotIpcResult;
    assert.equal(okRes.ok, true);
    if (okRes.ok) {
      assert.equal(okRes.mimeType, "image/png");
      assert.equal(okRes.mode, "interactive");
      assert.equal(okRes.byteLength, VALID_PNG.byteLength);
      assert.deepEqual(new Uint8Array(Buffer.from(okRes.base64, "base64")), VALID_PNG);
    }

    payloadToWrite = new TextEncoder().encode("not a png");
    const badRes = (await handler(
      { sender: {}, senderFrame: {} },
      { mode: "interactive" },
    )) as MacSnapShotIpcResult;
    assert.equal(badRes.ok, false);
    if (!badRes.ok) {
      assert.equal(badRes.code, "CAPTURE_INVALID_PNG");
    }
  });

  it("returns structured UNSUPPORTED_PLATFORM on non-macOS hosts", async () => {
    const { ipcMain, handlers } = createFakeIpcMain();
    installMacSnapShotIpc({
      ipcMain,
      isTrustedInvoke: () => true,
      deps: {
        platform: "linux",
        checkScreenRecordingAccess: () => "granted",
      },
    });

    const handler = handlers.get(IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE)!;
    const res = (await handler({ sender: {}, senderFrame: {} }, { mode: "interactive" })) as MacSnapShotIpcResult;
    assert.equal(res.ok, false);
    if (!res.ok) {
      assert.equal(res.code, "UNSUPPORTED_PLATFORM");
    }
  });

  it("exposes captureMacSnapShot only on trusted preload pages using the exact IPC channel", async () => {
    const trusted = loadPreload({
      commit: "abc123",
      branch: "goat2",
      builtAt: null,
      dirty: false,
    });
    assert.equal(typeof trusted.desktop.captureMacSnapShot, "function");
    await trusted.desktop.captureMacSnapShot?.({ mode: "interactive" });
    assert.deepEqual(trusted.invokes, [
      { channel: IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE, args: [{ mode: "interactive" }] },
    ]);

    const untrusted = loadPreload(null);
    assert.equal(untrusted.desktop.captureMacSnapShot, undefined);
    assert.equal(untrusted.desktop.getSnapShotState, undefined);
    assert.equal(untrusted.desktop.updateSnapShotSettings, undefined);
    assert.equal(untrusted.desktop.onSnapShotEvent, undefined);
  });

  it("allows interactive window picker (window without windowId) and validates includeContext", async () => {
    assert.equal(parseMacSnapShotOptions({ mode: "window", includeContext: false }).ok, true);
    assert.equal(parseMacSnapShotOptions({ mode: "window", includeContext: "yes" }).ok, false);

    const { ipcMain, handlers } = createFakeIpcMain();
    let seenOptions: MacSnapShotOptions | null = null;
    installMacSnapShotIpc({
      ipcMain,
      isTrustedInvoke: () => true,
      deps: {
        platform: "darwin",
        checkScreenRecordingAccess: () => "granted",
      },
      capture: async (opts) => {
        seenOptions = opts;
        return {
          mimeType: "image/png",
          mode: opts.mode,
          byteLength: VALID_PNG.byteLength,
          bytes: VALID_PNG,
        };
      },
    });

    const handler = handlers.get(IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE)!;
    const interactiveWindow = (await handler(
      { sender: {}, senderFrame: {} },
      { mode: "window" },
    )) as MacSnapShotIpcResult;
    assert.equal(interactiveWindow.ok, true);
    assert.deepEqual(seenOptions, { mode: "window" });

    const silentWindow = (await handler(
      { sender: {}, senderFrame: {} },
      { mode: "window", windowId: 77 },
    )) as MacSnapShotIpcResult;
    assert.equal(silentWindow.ok, false);
    if (!silentWindow.ok) {
      assert.equal(silentWindow.code, "MODE_NOT_ALLOWED");
    }
  });

  it("serves live SNAPSHOT_GET_STATE for darwin and non-darwin platforms and rejects untrusted callers", async () => {
    const { ipcMain, handlers } = createFakeIpcMain();
    const darwinController = installMacSnapShotIpc({
      ipcMain,
      isTrustedInvoke: (ev) => ev.senderFrame !== null,
      checkAccessibilityAccess: () => true,
      deps: {
        platform: "darwin",
        checkScreenRecordingAccess: () => "granted",
      },
    });

    const getState = handlers.get(IPC_CHANNELS.SNAPSHOT_GET_STATE)!;
    await assert.rejects(
      () => Promise.resolve(getState({ sender: {}, senderFrame: null })),
      /Untrusted IPC sender/,
    );

    const darwinState = (await getState({ sender: {}, senderFrame: {} })) as DesktopSnapShotState;
    assert.equal(darwinState.supported, true);
    assert.equal(darwinState.platform, "darwin");
    assert.equal(darwinState.unsupportedReason, null);
    assert.equal(darwinState.screenRecordingStatus, "granted");
    assert.equal(darwinState.accessibilityGranted, true);
    assert.equal(darwinState.capturing, false);
    assert.equal(darwinState.settings.shortcut, DEFAULT_SNAPSHOT_SHORTCUT);
    darwinController.dispose();
    assert.equal(handlers.has(IPC_CHANNELS.SNAPSHOT_GET_STATE), false);
    assert.equal(handlers.has(IPC_CHANNELS.SNAPSHOT_UPDATE_SETTINGS), false);

    const linuxFake = createFakeIpcMain();
    installMacSnapShotIpc({
      ipcMain: linuxFake.ipcMain,
      isTrustedInvoke: () => true,
      deps: {
        platform: "linux",
        checkScreenRecordingAccess: () => "granted",
      },
    });
    const linuxState = (await linuxFake.handlers.get(IPC_CHANNELS.SNAPSHOT_GET_STATE)!({
      sender: {},
      senderFrame: {},
    })) as DesktopSnapShotState;
    assert.equal(linuxState.supported, false);
    assert.equal(linuxState.platform, "linux");
    assert.equal(linuxState.unsupportedReason, UNSUPPORTED_PLATFORM_REASON);
    assert.equal(linuxState.screenRecordingStatus, "unknown");
    assert.equal(linuxState.accessibilityGranted, false);
  });

  it("validates, persists, re-syncs shortcuts, and broadcasts SNAPSHOT_UPDATE_SETTINGS", async () => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-snapshot-ipc-"));
    try {
      const settingsFilePath = join(dir, "snapshot-settings.json");
      const { ipcMain, handlers } = createFakeIpcMain();
      const registered = new Map<string, () => void>();
      const globalShortcut: GlobalShortcutApi = {
        register: (accel, cb) => {
          registered.set(accel, cb);
          return true;
        },
        unregister: (accel) => {
          registered.delete(accel);
        },
        isRegistered: (accel) => registered.has(accel),
      };
      const broadcasts: Array<{ readonly channel: string; readonly event: DesktopSnapShotEvent }> = [];
      const target: SnapShotBroadcastTarget = {
        isDestroyed: () => false,
        send: (channel, event) => {
          broadcasts.push({ channel, event });
        },
      };

      const controller = installMacSnapShotIpc({
        ipcMain,
        isTrustedInvoke: (ev) => ev.senderFrame !== null,
        globalShortcut,
        settingsFilePath,
        getBroadcastTargets: () => [target],
        deps: {
          platform: "darwin",
          checkScreenRecordingAccess: () => "granted",
        },
      });
      // Opt-in by default: global shortcut is NOT registered until user enables SnapShots.
      controller.syncShortcut();
      assert.equal(registered.has(DEFAULT_SNAPSHOT_SHORTCUT), false);

      const updateHandler = handlers.get(IPC_CHANNELS.SNAPSHOT_UPDATE_SETTINGS)!;
      await assert.rejects(
        () => Promise.resolve(updateHandler({ sender: {}, senderFrame: null }, { enabled: false })),
        /Untrusted IPC sender/,
      );
      await assert.rejects(
        () => Promise.resolve(updateHandler({ sender: {}, senderFrame: {} }, { unknownKey: 1 })),
        /Unexpected SnapShot setting/,
      );
      await assert.rejects(
        () => Promise.resolve(updateHandler({ sender: {}, senderFrame: {} }, { shortcut: "CommandOrControl+Escape" })),
        /Escape/i,
      );

      const nextState = (await updateHandler(
        { sender: {}, senderFrame: {} },
        {
          enabled: true,
          shortcut: "cmdorctrl+alt+s",
          defaultMode: "window",
          includeAccessibility: false,
          playSound: false,
        },
      )) as DesktopSnapShotState;

      assert.equal(nextState.settings.enabled, true);
      assert.equal(nextState.settings.shortcut, "CommandOrControl+Alt+S");
      assert.equal(nextState.settings.defaultMode, "window");
      assert.equal(nextState.settings.includeAccessibility, false);
      assert.equal(nextState.settings.playSound, false);
      assert.equal(nextState.shortcutRegistered, true);
      assert.equal(registered.has(DEFAULT_SNAPSHOT_SHORTCUT), false);
      assert.equal(registered.has("CommandOrControl+Alt+S"), true);
      assert.equal(readSnapShotSettings(settingsFilePath).shortcut, "CommandOrControl+Alt+S");
      assert.equal(broadcasts.length, 1);
      assert.equal(broadcasts[0]?.channel, IPC_CHANNELS.SNAPSHOT_EVENT);
      assert.equal(broadcasts[0]?.event.type, "state");

      controller.dispose();
      assert.equal(registered.size, 0);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("never reads frontmost context for composer captures or when includeAccessibility is disabled, and surfaces settings write errors", async () => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-snapshot-ipc-err-"));
    try {
      let contextCalls = 0;
      const { ipcMain, handlers } = createFakeIpcMain();
      const controller = installMacSnapShotIpc({
        ipcMain,
        isTrustedInvoke: () => true,
        // Point settingsFilePath at an existing directory so writeFileSync fails deterministically.
        settingsFilePath: dir,
        initialSettings: {
          enabled: true,
          shortcut: DEFAULT_SNAPSHOT_SHORTCUT,
          includeAccessibility: true,
          defaultMode: "interactive",
          playSound: true,
        },
        readActiveWindowContext: async () => {
          contextCalls += 1;
          return {
            appName: "GOAT",
            windowTitle: "Private Thread",
            capturedAt: "2026-12-02T14:50:00.000Z",
          };
        },
        capture: async (opts) => ({
          mimeType: "image/png",
          mode: opts.mode,
          byteLength: VALID_PNG.byteLength,
          bytes: VALID_PNG,
        }),
        deps: {
          platform: "darwin",
          checkScreenRecordingAccess: () => "granted",
        },
      });

      // 1. Composer IPC capture never calls readActiveWindowContext even when includeContext: true is sent.
      const captureHandler = handlers.get(IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE)!;
      const composerRes = (await captureHandler(
        { sender: {}, senderFrame: {} },
        { mode: "interactive", includeContext: true },
      )) as MacSnapShotIpcResult;
      assert.equal(composerRes.ok, true);
      if (composerRes.ok) {
        assert.equal(composerRes.context, undefined);
      }
      assert.equal(contextCalls, 0);

      // 2. Settings write failure rejects explicitly and does not mutate in-memory state.
      const updateHandler = handlers.get(IPC_CHANNELS.SNAPSHOT_UPDATE_SETTINGS)!;
      await assert.rejects(
        () => Promise.resolve(updateHandler({ sender: {}, senderFrame: {} }, { includeAccessibility: false })),
        /Failed to save SnapShot settings/,
      );
      const stateAfterFail = await controller.getState();
      assert.equal(stateAfterFail.settings.includeAccessibility, true);
      controller.dispose();

      // 3. Shortcut capture with includeAccessibility: false skips context read entirely.
      const { ipcMain: ipcMain2 } = createFakeIpcMain();
      const controller2 = installMacSnapShotIpc({
        ipcMain: ipcMain2,
        isTrustedInvoke: () => true,
        initialSettings: {
          enabled: true,
          shortcut: DEFAULT_SNAPSHOT_SHORTCUT,
          includeAccessibility: false,
          defaultMode: "interactive",
          playSound: true,
        },
        readActiveWindowContext: async () => {
          contextCalls += 1;
          return {
            appName: "Mail",
            windowTitle: "Confidential Subject",
            capturedAt: "2026-12-02T14:50:00.000Z",
          };
        },
        capture: async (opts) => ({
          mimeType: "image/png",
          mode: opts.mode,
          byteLength: VALID_PNG.byteLength,
          bytes: VALID_PNG,
        }),
        deps: {
          platform: "darwin",
          checkScreenRecordingAccess: () => "granted",
        },
      });
      const shortcutRes = await controller2.triggerShortcutCapture();
      assert.ok(shortcutRes !== null && shortcutRes.ok);
      assert.equal(shortcutRes.context, undefined);
      assert.equal(contextCalls, 0);
      controller2.dispose();
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("reads context before revealing GOAT on shortcut trigger, handles cancel/error, and enforces 250ms cooldown", async () => {
    const { ipcMain } = createFakeIpcMain();
    const sequence: string[] = [];
    const broadcasts: DesktopSnapShotEvent[] = [];
    let currentMs = 1_000;
    let outcome: "ok" | "cancel" | "denied" = "ok";

    const controller = installMacSnapShotIpc({
      ipcMain,
      isTrustedInvoke: () => true,
      now: () => currentMs,
      initialSettings: {
        enabled: true,
        shortcut: DEFAULT_SNAPSHOT_SHORTCUT,
        includeAccessibility: true,
        defaultMode: "window",
        playSound: true,
      },
      getBroadcastTargets: () => [
        {
          isDestroyed: () => false,
          send: (_channel, event) => {
            broadcasts.push(event);
          },
        },
      ],
      revealMainWindow: () => {
        sequence.push("reveal");
      },
      readActiveWindowContext: async ({ includeAccessibility }) => {
        sequence.push(`context:${String(includeAccessibility)}`);
        return {
          appName: "Cursor",
          windowTitle: "README.md",
          bundleId: "com.todesktop.230313mzl4w4u92",
          capturedAt: "2026-12-02T14:35:00.000Z",
        };
      },
      capture: async (opts) => {
        sequence.push(`capture:${opts.mode}`);
        if (outcome === "cancel") {
          throw new MacSnapShotError("CAPTURE_CANCELLED", "cancelled");
        }
        if (outcome === "denied") {
          throw new MacSnapShotError("SCREEN_RECORDING_PERMISSION_DENIED", "denied", "denied");
        }
        return {
          mimeType: "image/png",
          mode: opts.mode,
          byteLength: VALID_PNG.byteLength,
          bytes: VALID_PNG,
        };
      },
      deps: {
        platform: "darwin",
        checkScreenRecordingAccess: () => "granted",
      },
    });

    // 1. Success: context read BEFORE capture and reveal!
    const okRes = await controller.triggerShortcutCapture();
    assert.ok(okRes !== null && okRes.ok);
    assert.equal(okRes.context?.appName, "Cursor");
    assert.deepEqual(sequence, ["context:true", "capture:window", "reveal"]);
    assert.deepEqual(
      broadcasts.map((e) => e.type),
      ["capturing", "captured"],
    );

    // 2. Cooldown within 250ms returns null without firing.
    currentMs += 100;
    const cooled = await controller.triggerShortcutCapture();
    assert.equal(cooled, null);

    // 3. Cancel after cooldown does NOT reveal GOAT and broadcasts cancelled.
    currentMs += 300;
    sequence.length = 0;
    broadcasts.length = 0;
    outcome = "cancel";
    const cancelRes = await controller.triggerShortcutCapture();
    assert.ok(cancelRes !== null && !cancelRes.ok && cancelRes.code === "CAPTURE_CANCELLED");
    assert.deepEqual(sequence, ["context:true", "capture:window"]);
    assert.deepEqual(
      broadcasts.map((e) => e.type),
      ["capturing", "cancelled"],
    );

    // 4. Error reveals GOAT and broadcasts error with accessStatus.
    currentMs += 300;
    sequence.length = 0;
    broadcasts.length = 0;
    outcome = "denied";
    const errRes = await controller.triggerShortcutCapture();
    assert.ok(errRes !== null && !errRes.ok && errRes.code === "SCREEN_RECORDING_PERMISSION_DENIED");
    assert.deepEqual(sequence, ["context:true", "capture:window", "reveal"]);
    assert.equal(broadcasts[1]?.type, "error");
    if (broadcasts[1]?.type === "error") {
      assert.equal(broadcasts[1].accessStatus, "denied");
    }
  });

  it("exposes SnapShot state/settings/events on trusted preload and validates incoming event payloads", async () => {
    const trusted = loadPreload({
      commit: "abc123",
      branch: "goat2",
      builtAt: null,
      dirty: false,
    });
    assert.equal(typeof trusted.desktop.getSnapShotState, "function");
    assert.equal(typeof trusted.desktop.updateSnapShotSettings, "function");
    assert.equal(typeof trusted.desktop.onSnapShotEvent, "function");

    await trusted.desktop.getSnapShotState?.();
    await trusted.desktop.updateSnapShotSettings?.({ enabled: false });
    assert.deepEqual(trusted.invokes, [
      { channel: IPC_CHANNELS.SNAPSHOT_GET_STATE, args: [] },
      { channel: IPC_CHANNELS.SNAPSHOT_UPDATE_SETTINGS, args: [{ enabled: false }] },
    ]);

    const received: DesktopSnapShotEvent[] = [];
    const unsubscribe = trusted.desktop.onSnapShotEvent?.((event) => {
      received.push(event);
    });
    assert.equal(trusted.listenerCount(IPC_CHANNELS.SNAPSHOT_EVENT), 1);

    // Malformed payloads are dropped.
    trusted.emit(IPC_CHANNELS.SNAPSHOT_EVENT, null);
    trusted.emit(IPC_CHANNELS.SNAPSHOT_EVENT, { type: "capturing", source: "bogus", mode: "interactive" });
    trusted.emit(IPC_CHANNELS.SNAPSHOT_EVENT, { type: "captured", source: "shortcut", result: { ok: false } });
    assert.equal(received.length, 0);

    // Valid events are delivered.
    trusted.emit(IPC_CHANNELS.SNAPSHOT_EVENT, {
      type: "capturing",
      source: "shortcut",
      mode: "interactive",
    });
    trusted.emit(IPC_CHANNELS.SNAPSHOT_EVENT, {
      type: "cancelled",
      source: "shortcut",
    });
    assert.equal(received.length, 2);
    assert.equal(received[0]?.type, "capturing");
    assert.equal(received[1]?.type, "cancelled");

    unsubscribe?.();
    assert.equal(trusted.listenerCount(IPC_CHANNELS.SNAPSHOT_EVENT), 0);
  });
});
