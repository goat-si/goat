import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import * as NodeFS from "node:fs/promises";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";

import { IPC_CHANNELS } from "../ipcChannels.ts";
import {
  installMacSnapShotIpc,
  normalizeScreenRecordingAccessStatus,
  parseMacSnapShotOptions,
  type MacSnapShotIpcEvent,
  type MacSnapShotIpcMain,
  type MacSnapShotIpcResult,
  type MacSnapShotOptions,
} from "./index.ts";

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
  const exposed: Record<string, unknown> = {};

  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build }),
    send: () => undefined,
    invoke: (channel: string, ...args: unknown[]) => {
      invokes.push({ channel, args });
      return Promise.resolve({ ok: true, channel, args });
    },
    on: () => undefined,
    removeListener: () => undefined,
  };

  const source = readFileSync(new URL("../preload.cts", import.meta.url), "utf8");
  runInNewContext(stripTypeScriptTypes(source, { mode: "strip" }), {
    require: () => ({
      ipcRenderer,
      contextBridge: {
        exposeInMainWorld: (name: string, value: unknown) => {
          exposed[name] = value;
        },
      },
      webFrame: { getZoomFactor: () => 1 },
      webUtils: {},
    }),
    process,
    Date,
  });

  return {
    desktop: exposed["goat2Desktop"] as {
      readonly captureMacSnapShot?: (options: MacSnapShotOptions) => Promise<MacSnapShotIpcResult>;
    },
    invokes,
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
    assert.equal(captureCalled, false);
  });

  it("round-trips valid PNG capture over IPC as base64 and rejects invalid PNG output", async () => {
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
      { mode: "display", displayIndex: 1 },
    )) as MacSnapShotIpcResult;
    assert.equal(okRes.ok, true);
    if (okRes.ok) {
      assert.equal(okRes.mimeType, "image/png");
      assert.equal(okRes.mode, "display");
      assert.equal(okRes.byteLength, VALID_PNG.byteLength);
      assert.deepEqual(new Uint8Array(Buffer.from(okRes.base64, "base64")), VALID_PNG);
    }

    payloadToWrite = new TextEncoder().encode("not a png");
    const badRes = (await handler(
      { sender: {}, senderFrame: {} },
      { mode: "display" },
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
    await trusted.desktop.captureMacSnapShot?.({ mode: "display", displayIndex: 1 });
    assert.deepEqual(trusted.invokes, [
      { channel: IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE, args: [{ mode: "display", displayIndex: 1 }] },
    ]);

    const untrusted = loadPreload(null);
    assert.equal(untrusted.desktop.captureMacSnapShot, undefined);
  });
});
