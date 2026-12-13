// Verifies preload.cts exposes W2-H preview session, clearCookies/clearCache, and downloads
// bridges on trusted pages (without touching desktop.passkeys) and withholds them from untrusted pages.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import type { DesktopPreviewBridge, DesktopPreviewDownloadRecord } from "./preview/previewContracts.ts";
import { preloadRequire } from "./testing/preloadRequire.ts";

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
    desktop: exposed["goat2Desktop"] as {
      readonly preview?: DesktopPreviewBridge;
      readonly passkeys?: unknown;
    },
    invokes,
    listeners,
  };
}

describe("preload W2-H preview bridges", () => {
  it("exposes session config/clear and downloads bridges on trusted pages while preserving native desktop.passkeys", async () => {
    const { desktop, invokes, listeners } = loadPreload({
      commit: "abc123",
      branch: "goat2",
      builtAt: null,
      dirty: false,
    });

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
