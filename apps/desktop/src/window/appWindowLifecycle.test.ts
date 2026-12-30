import assert from "node:assert/strict";
import { describe, it } from "node:test";
import type * as Electron from "electron";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { attachAppWindowLifecycle, type AppWindowLifecycleDeps } from "./appWindowLifecycle.ts";

/** An app window with the parts the hooks touch: its page's events and sends, zoom, and its macOS traffic lights. */
class FakeWindow {
  destroyed = false;
  fullScreen = false;
  buttons: { x: number; y: number } | null = null;
  readonly overlays: unknown[] = [];
  readonly sent: string[] = [];
  readonly sentPayloads: Array<[string, unknown]> = [];
  readonly listeners = new Map<string, Array<(...args: unknown[]) => void>>();
  url = "goat2-dev://app/popout/thread/t-1";
  zoomLevel = 0;
  readonly webContents = {
    on: (event: string, listener: (...args: unknown[]) => void) => {
      this.listeners.set(event, [...(this.listeners.get(event) ?? []), listener]);
    },
    send: (channel: string, ...payload: unknown[]) => {
      this.sent.push(channel);
      this.sentPayloads.push([channel, payload[0]]);
    },
    getURL: () => this.url,
    getZoomLevel: () => this.zoomLevel,
    setZoomLevel: (level: number) => {
      this.zoomLevel = level;
    },
    getZoomFactor: () => Math.pow(1.2, this.zoomLevel),
  };
  isDestroyed() {
    return this.destroyed;
  }
  readonly windowListeners = new Map<string, Array<() => void>>();
  on(event: string, listener: () => void) {
    this.windowListeners.set(event, [...(this.windowListeners.get(event) ?? []), listener]);
    return this;
  }
  emitWindow(event: string) {
    for (const listener of this.windowListeners.get(event) ?? []) listener();
  }
  isFullScreen() {
    return this.fullScreen;
  }
  setWindowButtonPosition(position: { x: number; y: number }) {
    this.buttons = position;
  }
  setTitleBarOverlay(overlay: unknown) {
    this.overlays.push(overlay);
  }
  emit(event: string, ...args: unknown[]) {
    for (const listener of this.listeners.get(event) ?? []) listener(...args);
  }
  get asWindow(): Electron.BrowserWindow {
    return this as unknown as Electron.BrowserWindow;
  }
}

function attach(win: FakeWindow, overrides: Partial<AppWindowLifecycleDeps> = {}) {
  let quittingForUpdate = false;
  attachAppWindowLifecycle(win.asWindow, {
    platform: "darwin",
    isAppUrl: (url) => url?.startsWith("goat2-dev://app/") === true,
    isQuittingForUpdate: () => quittingForUpdate,
    onZoom: () => undefined,
    syncButtonsOnLoad: true,
    ...overrides,
  });
  return { quitForUpdate: () => (quittingForUpdate = true) };
}

describe("app window lifecycle (#5630)", () => {
  it("lets an update quit past the page's beforeunload, and only an update quit", () => {
    const win = new FakeWindow();
    const { quitForUpdate } = attach(win);
    let prevented = 0;
    const event = { preventDefault: () => { prevented++; } };
    win.emit("will-prevent-unload", event);
    assert.equal(prevented, 0);
    quitForUpdate();
    win.emit("will-prevent-unload", event);
    assert.equal(prevented, 1);
  });

  it("tells the page when macOS full screen hides or shows the traffic lights, and again after a reload", () => {
    const win = new FakeWindow();
    attach(win, { syncButtonsOnLoad: false });
    const fullscreenSends = () =>
      win.sentPayloads.filter(([channel]) => channel === IPC_CHANNELS.WINDOW_FULLSCREEN).map(([, value]) => value);
    win.fullScreen = true;
    win.emitWindow("enter-full-screen");
    assert.deepEqual(fullscreenSends(), [true]);
    win.emit("did-finish-load");
    assert.deepEqual(fullscreenSends(), [true, true], "a reload in full screen learns it on load");
    win.fullScreen = false;
    win.emitWindow("leave-full-screen");
    assert.deepEqual(fullscreenSends(), [true, true, false]);
    assert.deepEqual(win.buttons, { x: 16, y: 13 }, "leaving full screen puts the buttons back (AppKit may reset them)");
    win.url = "https://untrusted.example/";
    win.emit("did-finish-load");
    assert.deepEqual(fullscreenSends(), [true, true, false], "only the app's own page is told");
    win.destroyed = true;
    win.emitWindow("enter-full-screen");
    assert.deepEqual(fullscreenSends(), [true, true, false]);
  });
});
