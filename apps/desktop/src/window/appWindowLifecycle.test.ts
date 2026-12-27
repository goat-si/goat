import assert from "node:assert/strict";
import { describe, it } from "node:test";
import type * as Electron from "electron";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { attachAppWindowLifecycle, zoomAppWindow, type AppWindowLifecycleDeps } from "./appWindowLifecycle.ts";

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
  const zooms: string[] = [];
  let quittingForUpdate = false;
  attachAppWindowLifecycle(win.asWindow, {
    platform: "darwin",
    isAppUrl: (url) => url?.startsWith("goat2-dev://app/") === true,
    isQuittingForUpdate: () => quittingForUpdate,
    onZoom: (direction) => zooms.push(direction),
    syncButtonsOnLoad: true,
    ...overrides,
  });
  return { zooms, quitForUpdate: () => (quittingForUpdate = true) };
}

describe("app window lifecycle (#5630)", () => {
  it("forwards a trackpad scroll end to the page, and nothing else, while the window lives", () => {
    const win = new FakeWindow();
    attach(win);
    win.emit("input-event", {}, { type: "gestureScrollBegin" });
    win.emit("input-event", {}, { type: "gestureScrollEnd" });
    assert.deepEqual(win.sent, [IPC_CHANNELS.TRACKPAD_SCROLL_END]);
    win.destroyed = true;
    win.emit("input-event", {}, { type: "gestureScrollEnd" });
    assert.deepEqual(win.sent, [IPC_CHANNELS.TRACKPAD_SCROLL_END]);
  });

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

  it("hands a wheel or pinch zoom in the window to its zoom", () => {
    const win = new FakeWindow();
    const { zooms } = attach(win);
    win.emit("zoom-changed", {}, "in");
    win.emit("zoom-changed", {}, "out");
    win.destroyed = true;
    win.emit("zoom-changed", {}, "in");
    assert.deepEqual(zooms, ["in", "out"]);
  });

  it("centres a popout's traffic lights in its zoomed top bar when the app page loads, on macOS only", () => {
    const win = new FakeWindow();
    win.zoomLevel = 1;
    attach(win);
    win.url = "https://example.com/";
    win.emit("did-finish-load");
    assert.equal(win.buttons, null);
    win.url = "goat2-dev://app/popout/thread/t-1";
    win.emit("did-finish-load");
    // 40 px top bar at 1.2x: centre 24, less the 7 px button radius.
    assert.deepEqual(win.buttons, { x: 16, y: 17 });
    const linux = new FakeWindow();
    attach(linux, { platform: "linux" });
    linux.emit("did-finish-load");
    assert.equal(linux.buttons, null);
    const main = new FakeWindow();
    attach(main, { syncButtonsOnLoad: false });
    main.emit("did-finish-load");
    assert.equal(main.buttons, null);
  });

  it("zooms the window half a step and re-centres the traffic lights of every app window on the page's origin", () => {
    const main = new FakeWindow();
    const popout = new FakeWindow();
    const windows = () => [main.asWindow, popout.asWindow];
    zoomAppWindow("in", popout.asWindow, windows, "darwin");
    assert.equal(popout.zoomLevel, 0.5);
    // Chromium gave the main window the same level (one per origin): both follow.
    main.zoomLevel = 0.5;
    zoomAppWindow("in", popout.asWindow, windows, "darwin");
    assert.equal(popout.zoomLevel, 1);
    assert.deepEqual(popout.buttons, { x: 16, y: 17 });
    assert.deepEqual(main.buttons, { x: 16, y: Math.round((40 * Math.pow(1.2, 0.5)) / 2 - 7) });
    zoomAppWindow("reset", popout.asWindow, windows, "darwin");
    assert.equal(popout.zoomLevel, 0);
    // Elsewhere there are no traffic lights; a closed window is left alone.
    const other = new FakeWindow();
    zoomAppWindow("out", other.asWindow, () => [other.asWindow], "win32");
    assert.equal(other.zoomLevel, -0.5);
    assert.equal(other.buttons, null);
    other.destroyed = true;
    zoomAppWindow("in", other.asWindow, () => [other.asWindow], "win32");
    assert.equal(other.zoomLevel, -0.5);
  });

  it("keeps every built-in browser page at its own zoom when a window zooms (Electron gives guests the window's)", () => {
    const main = new FakeWindow();
    const popout = new FakeWindow();
    attach(main);
    attach(popout);
    const pages = [1.25, 1].map((factor) => {
      const page = { factor, gone: () => {}, once: (_event: "destroyed", listener: () => void) => { page.gone = listener; }, getZoomFactor: () => page.factor, setZoomFactor: (next: number) => { page.factor = next; } };
      return page;
    });
    for (const page of pages) main.emit("did-attach-webview", {}, page);
    let close = () => {};
    const closed = { once: (_event: "destroyed", listener: () => void) => { close = listener; }, getZoomFactor: () => assert.fail("closed page"), setZoomFactor: () => assert.fail("closed page") };
    main.emit("did-attach-webview", {}, closed);
    close();
    // The app windows share one origin, so a popout's zoom reaches the main window's pages too.
    const inherit = popout.webContents.setZoomLevel;
    popout.webContents.setZoomLevel = (level) => { inherit(level); for (const page of pages) page.factor = Math.pow(1.2, level); };
    zoomAppWindow("in", popout.asWindow, () => [main.asWindow, popout.asWindow], "linux");
    assert.equal(popout.zoomLevel, 0.5);
    assert.deepEqual(pages.map((page) => page.factor), [1.25, 1]);
    for (const page of pages) page.gone();
  });

  it("re-centres the traffic lights when a window leaves full screen after a zoom made there, on macOS", () => {
    const win = new FakeWindow();
    attach(win, { syncButtonsOnLoad: false });
    win.fullScreen = true;
    zoomAppWindow("in", win.asWindow, () => [win.asWindow], "darwin");
    zoomAppWindow("in", win.asWindow, () => [win.asWindow], "darwin");
    assert.equal(win.buttons, null, "full screen hides the traffic lights: no sync there");
    win.fullScreen = false;
    win.emitWindow("leave-full-screen");
    assert.deepEqual(win.buttons, { x: 16, y: 17 });
    const linux = new FakeWindow();
    attach(linux, { platform: "linux" });
    assert.equal(linux.windowListeners.size, 0);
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

  it("syncs Windows/Linux titleBarOverlay symbolColor on did-change-theme-color and deduplicates unchanged polarity", () => {
    const win = new FakeWindow();
    attach(win, { platform: "win32" });
    win.emit("did-change-theme-color", {}, "#0e1117");
    win.emit("did-change-theme-color", {}, "#171b22"); // still dark -> deduplicated
    win.emit("did-change-theme-color", {}, null); // navigation reset -> ignored
    win.emit("did-change-theme-color", {}, "#f5f5f5"); // switched to light -> synced
    win.url = "https://untrusted.example/";
    win.emit("did-change-theme-color", {}, "#0e1117"); // non-app URL -> ignored
    assert.deepEqual(win.overlays, [
      { color: "#01000000", height: 40, symbolColor: "#f8fafc" },
      { color: "#01000000", height: 40, symbolColor: "#1f2937" },
    ]);

    const mac = new FakeWindow();
    attach(mac, { platform: "darwin" });
    mac.emit("did-change-theme-color", {}, "#0e1117");
    assert.deepEqual(mac.overlays, []);
  });

  it("applies non-macOS menu bar policy and syncs live backgroundColor/overlay on trusted did-change-theme-color", () => {
    const calls: string[] = [];
    const bg: string[] = [];
    const overlays: unknown[] = [];
    const win = Object.assign(new FakeWindow(), {
      setAutoHideMenuBar: (value: boolean) => calls.push(`autoHide:${String(value)}`),
      setMenuBarVisibility: (value: boolean) => calls.push(`visible:${String(value)}`),
      setBackgroundColor: (color: string) => bg.push(color),
      setTitleBarOverlay: (opts: unknown) => overlays.push(opts),
    });
    attach(win, { platform: "linux", syncButtonsOnLoad: false });
    assert.deepEqual(calls, ["autoHide:true", "visible:false"]);

    // Untrusted URL is ignored.
    win.url = "https://example.com/";
    win.emit("did-change-theme-color", {}, "#ffffff");
    assert.deepEqual(bg, []);

    // Trusted app URL syncs background and titlebar overlay symbol contrast (40px transparent WCO overlay).
    win.url = "goat2-dev://app/popout/thread/t-1";
    win.emit("did-change-theme-color", {}, "#0d0f12");
    win.emit("did-change-theme-color", {}, "#ffffff");
    assert.deepEqual(bg, ["#0d0f12", "#ffffff"]);
    assert.deepEqual(overlays, [
      { color: "#01000000", height: 40, symbolColor: "#f8fafc" },
      { color: "#01000000", height: 40, symbolColor: "#1f2937" },
    ]);
  });

  it("skips repainting solid backgroundColor when shouldSyncBackgroundColor returns false (active macOS vibrancy)", () => {
    const bg: string[] = [];
    const win = Object.assign(new FakeWindow(), {
      setBackgroundColor: (color: string) => bg.push(color),
    });
    let translucent = true;
    attach(win, {
      platform: "darwin",
      syncButtonsOnLoad: false,
      shouldSyncBackgroundColor: () => !translucent,
    });

    win.emit("did-change-theme-color", {}, "#0b0b0d");
    assert.deepEqual(bg, []);

    translucent = false;
    win.emit("did-change-theme-color", {}, "#0b0b0d");
    assert.deepEqual(bg, ["#0b0b0d"]);
  });
});
