// Verifies preload.cts gives a trusted page the macOS window chrome its top-left controls follow: the full screen state
// main sends on goat2:window-fullscreen (with change listeners), and where the traffic lights end for this macOS.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { it } from "node:test";
import { runInNewContext } from "node:vm";
import { IPC_CHANNELS } from "./ipcChannels.ts";
import { preloadRequire } from "./testing/preloadRequire.ts";

interface WindowChromeApi {
  readonly getWindowFullscreenState?: () => boolean;
  readonly onWindowFullscreenStateChange?: (listener: (fullscreen: boolean) => void) => () => void;
  readonly getMacosTitlebarMetrics?: () => { generation: string; buttonsRightEdge: number } | null;
}

function loadPreload(options: {
  readonly trusted: boolean;
  readonly platform: NodeJS.Platform;
  readonly systemVersion?: string;
  readonly windowFullscreen?: boolean;
}) {
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const exposed: Record<string, unknown> = {};
  const build = options.trusted ? { commit: "abc", branch: "goat2", builtAt: null, dirty: false } : null;
  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build, windowFullscreen: options.windowFullscreen ?? false }),
    send: () => undefined,
    invoke: () => Promise.resolve(),
    on: (name: string, fn: (event: unknown, payload: unknown) => void) => {
      listeners.set(name, fn);
    },
    removeListener: (name: string, fn: unknown) => {
      if (listeners.get(name) === fn) listeners.delete(name);
    },
  };
  const fakeProcess = Object.create(process, {
    platform: { value: options.platform },
    getSystemVersion: { value: () => options.systemVersion ?? "" },
  }) as NodeJS.Process;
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
    process: fakeProcess,
    Date,
  });
  const emitFullscreen = (payload: unknown) => listeners.get(IPC_CHANNELS.WINDOW_FULLSCREEN)?.({}, payload);
  return { desktop: exposed["goat2Desktop"] as WindowChromeApi, emitFullscreen, listeners };
}

it("follows main's full screen pushes, ignores junk and repeats, and unsubscribes cleanly", () => {
  const { desktop, emitFullscreen } = loadPreload({ trusted: true, platform: "darwin", systemVersion: "26.6.2" });
  assert.equal(desktop.getWindowFullscreenState?.(), false);
  const seen: boolean[] = [];
  const off = desktop.onWindowFullscreenStateChange!((fullscreen) => seen.push(fullscreen));
  emitFullscreen(true);
  emitFullscreen(true);
  emitFullscreen("yes");
  assert.equal(desktop.getWindowFullscreenState!(), true);
  emitFullscreen(false);
  assert.deepEqual(seen, [true, false]);
  off();
  emitFullscreen(true);
  assert.deepEqual(seen, [true, false]);
  assert.equal(desktop.getWindowFullscreenState!(), true);
});

it("reports where the traffic lights end on Tahoe and on Sequoia, and nothing off macOS", () => {
  const tahoe = loadPreload({ trusted: true, platform: "darwin", systemVersion: "26.6.2" });
  assert.deepEqual(tahoe.desktop.getMacosTitlebarMetrics?.(), { generation: "tahoe", buttonsRightEdge: 76 });
  const sequoia = loadPreload({ trusted: true, platform: "darwin", systemVersion: "15.7.1" });
  assert.deepEqual(sequoia.desktop.getMacosTitlebarMetrics?.(), { generation: "sequoia", buttonsRightEdge: 70 });
  const windows = loadPreload({ trusted: true, platform: "win32", systemVersion: "10.0.26100" });
  assert.equal(windows.desktop.getMacosTitlebarMetrics?.(), null);
});

it("withholds the window chrome API and its channel from untrusted pages", () => {
  const { desktop, listeners } = loadPreload({ trusted: false, platform: "darwin", systemVersion: "26.6.2" });
  assert.equal(desktop.getWindowFullscreenState, undefined);
  assert.equal(desktop.onWindowFullscreenStateChange, undefined);
  assert.equal(desktop.getMacosTitlebarMetrics, undefined);
  assert.equal(listeners.has(IPC_CHANNELS.WINDOW_FULLSCREEN), false);
});

it("starts from main's answer, so a page reloaded in full screen paints without the traffic-light inset", () => {
  const reloaded = loadPreload({ trusted: true, platform: "darwin", systemVersion: "26.6.2", windowFullscreen: true });
  assert.equal(reloaded.desktop.getWindowFullscreenState?.(), true);
  const seen: boolean[] = [];
  reloaded.desktop.onWindowFullscreenStateChange!((fullscreen) => seen.push(fullscreen));
  reloaded.emitFullscreen(true);
  assert.deepEqual(seen, [], "the load-time push repeats the known state: no change");
  reloaded.emitFullscreen(false);
  assert.deepEqual(seen, [false]);
});

