import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { homedir } from "node:os";
import { join } from "node:path";
import { mkdirSync } from "node:fs";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import type { RelaySocket } from "../screen/ScreenRelay.ts";
import { ComputerUseHostFeed } from "./ComputerUseHostFeed.ts";
import {
  applyMiniHudDrag,
  clampMiniHudBounds,
  computeMiniHudBounds,
  ComputerUseMiniHud,
  formatElapsedDuration,
  HIDDEN_MINI_HUD_STATE,
  MINI_HUD_BOTTOM_MARGIN,
  MINI_HUD_HEIGHT,
  MINI_HUD_WIDTH,
  parseMiniHudAction,
  readMiniHudEnabledPref,
  renderMiniHudHtml,
  resolveMiniHudPlatformCapabilities,
  writeMiniHudEnabledPref,
  type MiniHudDisplay,
  type MiniHudElectron,
  type MiniHudRect,
  type MiniHudState,
  type MiniHudWindow,
} from "./ComputerUseMiniHud.ts";

class FakeMiniHudWindow implements MiniHudWindow {
  readonly options: Record<string, unknown>;
  readonly sent: Array<{ channel: string; payload: unknown }> = [];
  readonly alwaysOnTopCalls: Array<{ flag: boolean; level: string | undefined }> = [];
  readonly workspacesCalls: Array<{
    visible: boolean;
    options: { visibleOnFullScreen?: boolean; skipTransformProcessType?: boolean } | undefined;
  }> = [];
  readonly contentProtectionCalls: boolean[] = [];
  readonly setPositionCalls: Array<{ x: number; y: number }> = [];
  readonly setBoundsCalls: MiniHudRect[] = [];
  readonly loadedUrls: string[] = [];

  showInactiveCount = 0;
  showCount = 0;
  focusCount = 0;
  hideCount = 0;
  destroyCount = 0;
  windowOpenResult: { action: "deny" } | null = null;
  willNavigatePrevented = false;
  willAttachWebviewPrevented = false;

  private destroyed = false;
  private visible = false;
  private bounds: MiniHudRect;
  private readonly closedListeners: Array<() => void> = [];
  private readonly loadDeferred: { resolve: () => void; reject: (err: Error) => void } | null;
  private readonly loadPromise: Promise<void>;

  readonly webContents = {
    mainFrame: { id: "main-frame" },
    isDestroyed: () => this.destroyed,
    send: (channel: string, payload: unknown) => {
      this.sent.push({ channel, payload });
    },
    setZoomFactor: (_factor: number) => {},
    setWindowOpenHandler: (handler: () => { action: "deny" }) => {
      this.windowOpenResult = handler();
    },
    on: (event: "will-navigate" | "will-attach-webview", listener: (e: { preventDefault(): void }) => void) => {
      let prevented = false;
      listener({ preventDefault: () => { prevented = true; } });
      if (event === "will-navigate") this.willNavigatePrevented = prevented;
      if (event === "will-attach-webview") this.willAttachWebviewPrevented = prevented;
    },
  };

  constructor(options: Record<string, unknown>, deferLoad = false) {
    this.options = options;
    this.bounds = {
      x: typeof options.x === "number" ? options.x : 0,
      y: typeof options.y === "number" ? options.y : 0,
      width: typeof options.width === "number" ? options.width : MINI_HUD_WIDTH,
      height: typeof options.height === "number" ? options.height : MINI_HUD_HEIGHT,
    };
    if (deferLoad) {
      let res!: () => void;
      let rej!: (err: Error) => void;
      this.loadPromise = new Promise<void>((resolve, reject) => {
        res = resolve;
        rej = reject;
      });
      this.loadDeferred = { resolve: res, reject: rej };
    } else {
      this.loadPromise = Promise.resolve();
      this.loadDeferred = null;
    }
  }

  finishLoad(): void {
    this.loadDeferred?.resolve();
  }

  isDestroyed(): boolean {
    return this.destroyed;
  }

  isVisible(): boolean {
    return this.visible;
  }

  getBounds(): MiniHudRect {
    return { ...this.bounds };
  }

  setBounds(bounds: MiniHudRect): void {
    this.bounds = { ...bounds };
    this.setBoundsCalls.push({ ...bounds });
  }

  setPosition(x: number, y: number): void {
    this.bounds = { ...this.bounds, x, y };
    this.setPositionCalls.push({ x, y });
  }

  setAlwaysOnTop(flag: boolean, level?: string): void {
    this.alwaysOnTopCalls.push({ flag, level });
  }

  setVisibleOnAllWorkspaces(
    visible: boolean,
    options?: { visibleOnFullScreen?: boolean; skipTransformProcessType?: boolean },
  ): void {
    this.workspacesCalls.push({ visible, options });
  }

  setContentProtection(enable: boolean): void {
    this.contentProtectionCalls.push(enable);
  }

  show(): void {
    this.showCount += 1;
    this.visible = true;
  }

  focus(): void {
    this.focusCount += 1;
  }

  showInactive(): void {
    this.showInactiveCount += 1;
    this.visible = true;
  }

  hide(): void {
    this.hideCount += 1;
    this.visible = false;
  }

  destroy(): void {
    if (this.destroyed) return;
    this.destroyed = true;
    this.visible = false;
    this.destroyCount += 1;
    for (const fn of this.closedListeners.splice(0)) fn();
  }

  /** Simulates Electron closing the window during app.quit(); never prevented by the HUD. */
  closeForQuit(): void {
    this.destroy();
  }

  loadURL(url: string): Promise<void> {
    this.loadedUrls.push(url);
    return this.loadPromise;
  }

  once(event: "closed", listener: () => void): void {
    if (event === "closed") this.closedListeners.push(listener);
  }
}

function createFakeElectron(opts?: {
  primaryWorkArea?: MiniHudRect;
  secondaryWorkArea?: MiniHudRect;
  deferLoad?: boolean;
}) {
  const windows: FakeMiniHudWindow[] = [];
  const ipcListeners = new Map<
    string,
    Set<(event: { sender: unknown; senderFrame: unknown }, payload: unknown) => void>
  >();
  const displayListeners = new Map<string, Set<() => void>>();
  let primaryDisplay: MiniHudDisplay = {
    workArea: opts?.primaryWorkArea ?? { x: 0, y: 25, width: 1440, height: 825 },
  };
  const secondaryDisplay: MiniHudDisplay | undefined = opts?.secondaryWorkArea
    ? { workArea: opts.secondaryWorkArea }
    : undefined;

  const electron: MiniHudElectron = {
    BrowserWindow: class {
      constructor(ctorOptions: Record<string, unknown>) {
        const win = new FakeMiniHudWindow(ctorOptions, opts?.deferLoad === true);
        windows.push(win);
        return win;
      }
    } as unknown as MiniHudElectron["BrowserWindow"],
    ipcMain: {
      on(channel, listener) {
        let set = ipcListeners.get(channel);
        if (!set) {
          set = new Set();
          ipcListeners.set(channel, set);
        }
        set.add(listener);
      },
      removeListener(channel, listener) {
        ipcListeners.get(channel)?.delete(listener);
      },
    },
    screen: {
      getPrimaryDisplay: () => primaryDisplay,
      getDisplayNearestPoint: (point) => {
        if (secondaryDisplay && point.x >= secondaryDisplay.workArea.x) {
          return secondaryDisplay;
        }
        return primaryDisplay;
      },
      on(event, listener) {
        let set = displayListeners.get(event);
        if (!set) {
          set = new Set();
          displayListeners.set(event, set);
        }
        set.add(listener);
      },
      removeListener(event, listener) {
        displayListeners.get(event)?.delete(listener);
      },
    },
  };

  return {
    electron,
    windows,
    ipcListeners,
    displayListeners,
    setPrimaryWorkArea(workArea: MiniHudRect) {
      primaryDisplay = { workArea };
    },
    emitIpc(channel: string, event: { sender: unknown; senderFrame: unknown }, payload: unknown) {
      for (const listener of ipcListeners.get(channel) ?? []) {
        listener(event, payload);
      }
    },
    emitDisplay(event: "display-metrics-changed" | "display-removed") {
      for (const listener of displayListeners.get(event) ?? []) listener();
    },
  };
}

function makeActiveState(overrides?: Partial<MiniHudState>): MiniHudState {
  return {
    visible: true,
    phase: "acting",
    targetKind: "desktop",
    targetLabel: "Calculator",
    actionSummary: "Clicking 123 + 456",
    startedAtMs: 10_000,
    activeCount: 1,
    threadId: "t-calc",
    targetAppName: "Calculator",
    canResume: false,
    ...overrides,
  };
}

async function flushMicrotasks(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
}

describe("ComputerUseMiniHud pure helpers & markup", () => {
  it("formats elapsed durations cleanly", () => {
    assert.equal(formatElapsedDuration(-500), "0:00");
    assert.equal(formatElapsedDuration(0), "0:00");
    assert.equal(formatElapsedDuration(12_400), "0:12");
    assert.equal(formatElapsedDuration(65_000), "1:05");
    assert.equal(formatElapsedDuration(3_661_000), "1:01:01");
  });

  it("places default HUD at bottom-center above Dock and clamps drag deltas", () => {
    const workArea: MiniHudRect = { x: 0, y: 25, width: 1440, height: 825 };
    const bounds = computeMiniHudBounds(workArea);
    assert.equal(bounds.width, MINI_HUD_WIDTH);
    assert.equal(bounds.height, MINI_HUD_HEIGHT);
    assert.equal(bounds.x, Math.round((1440 - MINI_HUD_WIDTH) / 2));
    assert.equal(bounds.y, 25 + 825 - MINI_HUD_HEIGHT - MINI_HUD_BOTTOM_MARGIN);

    const dragged = applyMiniHudDrag(bounds, 10_000, -10_000, workArea);
    assert.equal(dragged.x, 1440 - MINI_HUD_WIDTH - 8);
    assert.equal(dragged.y, 25 + 8);

    const clamped = clampMiniHudBounds({ x: -200, y: 9999, width: 500, height: 56 }, workArea);
    assert.equal(clamped.x, 8);
    assert.equal(clamped.y, 25 + 825 - 56 - 8);
  });

  it("validates untrusted IPC action payloads strictly", () => {
    assert.deepEqual(parseMiniHudAction({ kind: "pause" }), { kind: "pause" });
    assert.deepEqual(parseMiniHudAction({ kind: "resume" }), { kind: "resume" });
    assert.deepEqual(parseMiniHudAction({ kind: "take-over" }), { kind: "take-over" });
    assert.deepEqual(parseMiniHudAction({ kind: "stop" }), { kind: "stop" });
    assert.deepEqual(parseMiniHudAction({ kind: "drag-delta", dx: 12.6, dy: -4.2 }), {
      kind: "drag-delta",
      dx: 13,
      dy: -4,
    });

    assert.equal(parseMiniHudAction(null), null);
    assert.equal(parseMiniHudAction({ kind: "unknown" }), null);
    assert.equal(parseMiniHudAction({ kind: "drag-delta", dx: Number.NaN, dy: 0 }), null);
    assert.equal(parseMiniHudAction({ kind: "drag-delta", dx: 5000, dy: 0 }), null);
  });

  it("renders calm, dark/light-aware markup with strict CSP and zero banned glyphs", () => {
    const html = renderMiniHudHtml();
    assert.match(html, /default-src 'none'; style-src 'unsafe-inline'/u);
    assert.doesNotMatch(html, /<script/iu);
    assert.equal(html.includes("\u25a0"), false);
    assert.match(html, /prefers-color-scheme:\s*dark/u);
    assert.match(html, /id="btn-toggle"/u);
    assert.match(html, /id="btn-takeover"/u);
    assert.match(html, /id="btn-stop"/u);
    assert.match(html, /id="stop-esc"[^>]*hidden/u);
  });

  it("persists enabled preference atomically and defaults to true", () => {
    const scratchBase = join(homedir(), ".cache", "goat2", "scratch", "cua_cm4");
    mkdirSync(scratchBase, { recursive: true });
    const dir = mkdtempSync(join(scratchBase, "pref-"));
    try {
      const prefFile = join(dir, "cua-mini-hud-pref.json");
      assert.equal(readMiniHudEnabledPref(prefFile), true);
      writeMiniHudEnabledPref(prefFile, false);
      assert.equal(readMiniHudEnabledPref(prefFile), false);
      writeMiniHudEnabledPref(prefFile, true);
      assert.equal(readMiniHudEnabledPref(prefFile), true);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("ComputerUseMiniHud window lifecycle, non-focus-stealing, and IPC", () => {
  it("destroys a hidden window after the grace period", async (context) => {
    context.mock.timers.enable({ apis: ["setTimeout"] });
    const fake = createFakeElectron();
    const hud = new ComputerUseMiniHud({ electron: fake.electron, preload: "/tmp/preload.cjs", handlers: { onPause() {}, onResume() {}, onTakeOver() {}, onStop() {} } });
    hud.update(makeActiveState());
    await flushMicrotasks();
    const win = fake.windows[0];
    assert.ok(win);
    hud.hide();
    context.mock.timers.tick(2_999);
    assert.equal(win.isDestroyed(), false);
    context.mock.timers.tick(1);
    assert.equal(win.isDestroyed(), true);
    assert.equal(fake.ipcListeners.get(IPC_CHANNELS.CUA_MINI_HUD_ACTION)?.size ?? 0, 0);
    hud.destroy();
  });
  it("shows with macOS floating panel flags, never steals focus, updates live, and hides cleanly", async () => {
    const fake = createFakeElectron();
    const calls: string[] = [];
    const hud = new ComputerUseMiniHud({
      electron: fake.electron,
      preload: "/tmp/cua-mini-hud-preload.cjs",
      platform: "darwin",
      handlers: {
        onPause: () => { calls.push("pause"); },
        onResume: () => { calls.push("resume"); },
        onTakeOver: () => { calls.push("take-over"); },
        onStop: () => { calls.push("stop"); },
      },
    });

    hud.update(makeActiveState());
    await flushMicrotasks();

    assert.equal(fake.windows.length, 1);
    const win = fake.windows[0]!;
    assert.equal(win.options.type, "panel");
    assert.equal(win.options.focusable, false);
    assert.equal(win.options.alwaysOnTop, true);
    assert.equal(win.options.frame, false);
    assert.equal(win.options.transparent, true);
    assert.equal(win.options.skipTaskbar, true);
    assert.equal(win.options.resizable, false);
    assert.equal(win.options.hasShadow, true);
    assert.equal(win.options.show, false);
    assert.deepEqual(win.options.webPreferences, {
      preload: "/tmp/cua-mini-hud-preload.cjs",
      sandbox: true,
      contextIsolation: true,
      nodeIntegration: false,
    });
    assert.deepEqual(win.alwaysOnTopCalls, [{ flag: true, level: "floating" }]);
    assert.deepEqual(win.workspacesCalls, [
      { visible: true, options: { visibleOnFullScreen: true, skipTransformProcessType: true } },
    ]);
    assert.deepEqual(win.contentProtectionCalls, [true]);
    assert.deepEqual(win.windowOpenResult, { action: "deny" });
    assert.equal(win.willNavigatePrevented, true);
    assert.equal(win.willAttachWebviewPrevented, true);

    // Non-focus-stealing proof
    assert.equal(win.showInactiveCount, 1);
    assert.equal(win.showCount, 0);
    assert.equal(win.focusCount, 0);
    assert.equal(hud.isVisible(), true);
    assert.equal(win.sent.length, 1);
    assert.equal(win.sent[0]?.channel, IPC_CHANNELS.CUA_MINI_HUD_STATE);

    // Live update while visible does not re-create window or call showInactive again
    hud.update(makeActiveState({ phase: "thinking", actionSummary: "Reading total" }));
    await flushMicrotasks();
    assert.equal(fake.windows.length, 1);
    assert.equal(win.showInactiveCount, 1);
    assert.equal(win.sent.length, 2);
    assert.equal((win.sent[1]?.payload as MiniHudState).actionSummary, "Reading total");

    // An already open HUD follows a new catalog, including its status and controls.
    const { setDesktopUiStrings } = await import("../i18n/desktopText.ts");
    hud.update(makeActiveState({ phase: "thinking", actionSummary: "Thinking" }));
    await flushMicrotasks();
    assert.equal(setDesktopUiStrings({ locale: "ko", strings: { hudThinking: "생각 중", hudPause: "일시정지" } }), true);
    await flushMicrotasks();
    const localized = win.sent.at(-1)?.payload as MiniHudState & { uiStrings: { pause: string } };
    assert.equal(localized.actionSummary, "생각 중");
    assert.equal(localized.uiStrings.pause, "일시정지");
    assert.equal(fake.windows.length, 1);
    setDesktopUiStrings({ locale: "en", strings: {} });
    await flushMicrotasks();

    // Hide parks the window briefly so a new session can reuse it.
    hud.update(HIDDEN_MINI_HUD_STATE);
    assert.equal(win.destroyCount, 0);
    assert.equal(hud.isVisible(), false);

    // Subsequent show recreates the floating window cleanly via showInactive (never steals focus)
    hud.update(makeActiveState({ phase: "needs_you", actionSummary: "Waiting for you" }));
    await flushMicrotasks();
    assert.equal(fake.windows.length, 1);
    const win2 = win;
    assert.equal(win2.showInactiveCount, 2);
    assert.equal(win2.showCount, 0);
    assert.equal(win2.focusCount, 0);

    // P0 regression check: OS/Electron quit closes the HUD window immediately without cancellation
    // so `will-quit` fires cleanly, and listeners detach on `closed`.
    win2.closeForQuit();
    assert.equal(win2.isDestroyed(), true);
    assert.equal(hud.isVisible(), false);
    assert.equal(fake.ipcListeners.get(IPC_CHANNELS.CUA_MINI_HUD_ACTION)?.size ?? 0, 0);
    assert.equal(fake.displayListeners.get("display-metrics-changed")?.size ?? 0, 0);

    // Explicit destroy on app quit is idempotent
    hud.destroy();
    assert.equal(win2.destroyCount, 1);
  });

  it("routes trusted HUD actions, ignores untrusted IPC, and clamps dragged position across displays", async () => {
    const fake = createFakeElectron({
      primaryWorkArea: { x: 0, y: 25, width: 1440, height: 825 },
      secondaryWorkArea: { x: 1440, y: 0, width: 1920, height: 1080 },
    });
    const calls: string[] = [];
    const hud = new ComputerUseMiniHud({
      electron: fake.electron,
      preload: "/tmp/cua-mini-hud-preload.cjs",
      platform: "darwin",
      handlers: {
        onPause: () => { calls.push("pause"); },
        onResume: () => { calls.push("resume"); },
        onTakeOver: () => { calls.push("take-over"); },
        onStop: () => { calls.push("stop"); },
      },
    });

    hud.update(makeActiveState());
    await flushMicrotasks();
    const win = fake.windows[0]!;

    // Reject spoofed sender or non-mainFrame
    fake.emitIpc(
      IPC_CHANNELS.CUA_MINI_HUD_ACTION,
      { sender: { fake: true }, senderFrame: win.webContents.mainFrame },
      { kind: "stop" },
    );
    fake.emitIpc(
      IPC_CHANNELS.CUA_MINI_HUD_ACTION,
      { sender: win.webContents, senderFrame: { id: "subframe" } },
      { kind: "stop" },
    );
    assert.deepEqual(calls, []);

    // Trusted actions route cleanly
    const trusted = { sender: win.webContents, senderFrame: win.webContents.mainFrame };
    fake.emitIpc(IPC_CHANNELS.CUA_MINI_HUD_ACTION, trusted, { kind: "pause" });
    fake.emitIpc(IPC_CHANNELS.CUA_MINI_HUD_ACTION, trusted, { kind: "resume" });
    fake.emitIpc(IPC_CHANNELS.CUA_MINI_HUD_ACTION, trusted, { kind: "take-over" });
    fake.emitIpc(IPC_CHANNELS.CUA_MINI_HUD_ACTION, trusted, { kind: "stop" });
    await flushMicrotasks();
    assert.deepEqual(calls, ["pause", "resume", "take-over", "stop"]);

    // Drag onto secondary monitor & verify reclamp on display change
    fake.emitIpc(IPC_CHANNELS.CUA_MINI_HUD_ACTION, trusted, { kind: "drag-delta", dx: 1200, dy: -100 });
    assert.equal(win.setPositionCalls.length, 1);
    const moved = win.getBounds();
    assert.ok(moved.x >= 1440);

    fake.setPrimaryWorkArea({ x: 0, y: 25, width: 1024, height: 700 });
    fake.emitDisplay("display-metrics-changed");
    hud.destroy();
  });

  it("never flashes visible if hidden while initial HTML load is still in flight, and respects enabled toggle", async () => {
    const fake = createFakeElectron({ deferLoad: true });
    const hud = new ComputerUseMiniHud({
      electron: fake.electron,
      preload: "/tmp/cua-mini-hud-preload.cjs",
      platform: "darwin",
      handlers: { onPause() {}, onResume() {}, onTakeOver() {}, onStop() {} },
    });

    hud.update(makeActiveState());
    assert.equal(fake.windows.length, 1);
    const win = fake.windows[0]!;
    hud.hide();
    win.finishLoad();
    await flushMicrotasks();
    assert.equal(win.showInactiveCount, 0);
    assert.equal(win.isDestroyed(), false);

    // Re-show creates a fresh window and displays via showInactive
    hud.update(makeActiveState());
    await flushMicrotasks();
    assert.equal(fake.windows.length, 1);
    const win2 = win;
    assert.equal(win2.showInactiveCount, 1);

    // Disabling via preference tears down the window; re-enabling restores while state is active
    hud.setEnabled(false);
    assert.equal(win2.isDestroyed(), false);
    assert.equal(hud.isVisible(), false);
    hud.setEnabled(true);
    await flushMicrotasks();
    assert.equal(fake.windows.length, 1);
    const win3 = win2;
    assert.equal(win3.showInactiveCount, 2);
    assert.equal(hud.isVisible(), true);
    hud.destroy();
  });

  it("wires cua-mini-hud-preload.cts cleanly (DOM updates, Pause/Resume toggle, Esc stop, drag)", () => {
    const elements = new Map<string, {
      textContent: string;
      hidden: boolean;
      disabled: boolean;
      dataset: Record<string, string>;
      style: Record<string, string>;
      attrs: Record<string, string>;
      listeners: Map<string, Array<(event: unknown) => void>>;
      addEventListener(type: string, fn: (event: unknown) => void): void;
      setAttribute(name: string, value: string): void;
      setPointerCapture(id: number): void;
      releasePointerCapture(id: number): void;
      closest(sel: string): unknown;
    }>();

    const makeEl = (id: string) => {
      const el = {
        textContent: "",
        hidden: false,
        disabled: false,
        dataset: {} as Record<string, string>,
        style: {} as Record<string, string>,
        attrs: {} as Record<string, string>,
        listeners: new Map<string, Array<(event: unknown) => void>>(),
        addEventListener(type: string, fn: (event: unknown) => void) {
          const list = this.listeners.get(type) ?? [];
          list.push(fn);
          this.listeners.set(type, list);
        },
        setAttribute(name: string, value: string) {
          this.attrs[name] = value;
        },
        setPointerCapture() {},
        releasePointerCapture() {},
        closest() {
          return null;
        },
      };
      elements.set(id, el);
      return el;
    };

    for (const id of [
      "pill",
      "dot",
      "target",
      "sep",
      "summary",
      "count",
      "timer",
      "btn-toggle",
      "btn-toggle-label",
      "icon-pause",
      "icon-resume",
      "btn-takeover",
      "btn-stop",
      "stop-esc",
    ]) {
      makeEl(id);
    }

    // Real HUD markup initializes these attributes from the desktop catalog.
    Object.assign(elements.get("btn-toggle")!.dataset, { pauseLabel: "Pause computer use", resumeLabel: "Resume computer use" });
    Object.assign(elements.get("btn-toggle-label")!.dataset, { pauseLabel: "Pause", resumeLabel: "Resume" });

    const docListeners = new Map<string, Array<(event: unknown) => void>>();
    const winListeners = new Map<string, Array<(event: unknown) => void>>();
    const ipcListeners = new Map<string, (event: unknown, payload: unknown) => void>();
    const sent: Array<[string, unknown]> = [];
    const intervals: Array<() => void> = [];
    let cleared = 0;

    const source = readFileSync(new URL("../cua-mini-hud-preload.cts", import.meta.url), "utf8");
    runInNewContext(stripTypeScriptTypes(source, { mode: "strip" }), {
      require: () => ({
        ipcRenderer: {
          on: (ch: string, fn: (e: unknown, p: unknown) => void) => { ipcListeners.set(ch, fn); },
          send: (ch: string, p: unknown) => { sent.push([ch, p]); },
        },
      }),
      document: {
        getElementById: (id: string) => elements.get(id) ?? null,
        addEventListener: (type: string, fn: (e: unknown) => void) => {
          const list = docListeners.get(type) ?? [];
          list.push(fn);
          docListeners.set(type, list);
        },
      },
      window: {
        addEventListener: (type: string, fn: (e: unknown) => void) => {
          const list = winListeners.get(type) ?? [];
          list.push(fn);
          winListeners.set(type, list);
        },
      },
      Date: { now: () => 22_000 },
      setInterval: (fn: () => void) => {
        intervals.push(fn);
        return intervals.length;
      },
      clearInterval: () => {
        cleared += 1;
      },
    });

    for (const fn of winListeners.get("DOMContentLoaded") ?? []) fn({});
    const pushState = ipcListeners.get(IPC_CHANNELS.CUA_MINI_HUD_STATE);
    assert.ok(pushState);

    pushState({}, makeActiveState({ startedAtMs: 10_000, activeCount: 2 }));
    assert.equal(elements.get("target")?.textContent, "Calculator");
    assert.equal(elements.get("summary")?.textContent, "Clicking 123 + 456");
    assert.equal(elements.get("count")?.textContent, "+1");
    assert.equal(elements.get("count")?.hidden, false);
    assert.equal(elements.get("timer")?.textContent, "0:12");
    assert.equal(elements.get("btn-toggle-label")?.textContent, "Pause");
    assert.equal(elements.get("stop-esc")?.hidden, true);

    // Esc badge only appears when escAvailable is explicitly true
    pushState({}, makeActiveState({ startedAtMs: 10_000, escAvailable: true }));
    assert.equal(elements.get("stop-esc")?.hidden, false);

    // Click Pause
    const lastSent = () => JSON.parse(JSON.stringify(sent.at(-1))) as unknown;
    for (const fn of elements.get("btn-toggle")?.listeners.get("click") ?? []) fn({});
    assert.deepEqual(lastSent(), [IPC_CHANNELS.CUA_MINI_HUD_ACTION, { kind: "pause" }]);

    // Switch to paused -> Resume button
    pushState({}, makeActiveState({ phase: "paused", canResume: true, startedAtMs: 10_000, pausedAtMs: 18_000 }));
    assert.equal(elements.get("btn-toggle-label")?.textContent, "Resume");
    assert.equal(elements.get("timer")?.textContent, "0:08");
    for (const fn of elements.get("btn-toggle")?.listeners.get("click") ?? []) fn({});
    assert.deepEqual(lastSent(), [IPC_CHANNELS.CUA_MINI_HUD_ACTION, { kind: "resume" }]);

    pushState({}, { ...makeActiveState({ phase: "paused", canResume: true, startedAtMs: 10_000 }), uiStrings: {
      controls: "컴퓨터 사용 제어", elapsed: "경과 시간", pauseAria: "일시정지", resumeAria: "컴퓨터 사용 재개",
      pause: "일시정지", resume: "재개", takeoverAria: "직접 제어", takeover: "직접 제어", stopAria: "컴퓨터 사용 중지", stop: "중지",
    } });
    assert.equal(elements.get("btn-toggle-label")?.textContent, "재개");
    assert.equal(elements.get("btn-toggle")?.attrs["aria-label"], "컴퓨터 사용 재개");
    assert.equal(elements.get("btn-takeover")?.textContent, "직접 제어");

    // Click Take over & press Escape -> Stop
    for (const fn of elements.get("btn-takeover")?.listeners.get("click") ?? []) fn({});
    assert.deepEqual(lastSent(), [IPC_CHANNELS.CUA_MINI_HUD_ACTION, { kind: "take-over" }]);
    for (const fn of docListeners.get("keydown") ?? []) fn({ key: "Escape", preventDefault() {} });
    assert.deepEqual(lastSent(), [IPC_CHANNELS.CUA_MINI_HUD_ACTION, { kind: "stop" }]);

    // Pointer drag emits drag-delta
    const pill = elements.get("pill")!;
    for (const fn of pill.listeners.get("pointerdown") ?? []) {
      fn({ button: 0, screenX: 100, screenY: 200, pointerId: 1, target: pill });
    }
    for (const fn of pill.listeners.get("pointermove") ?? []) {
      fn({ screenX: 125, screenY: 185 });
    }
    for (const fn of pill.listeners.get("pointerup") ?? []) {
      fn({ pointerId: 1 });
    }
    assert.deepEqual(lastSent(), [IPC_CHANNELS.CUA_MINI_HUD_ACTION, { kind: "drag-delta", dx: 25, dy: -15 }]);

    for (const fn of winListeners.get("unload") ?? []) fn({});
    assert.ok(cleared >= 1);
  });

  it("works end-to-end with ComputerUseHostFeed even when main GOAT window is closed", async () => {
    const fake = createFakeElectron();
    const sentFrames: Array<Record<string, unknown>> = [];
    const focusedApps: string[] = [];
    let socket!: RelaySocket;

    let feed!: ComputerUseHostFeed;
    const hud = new ComputerUseMiniHud({
      electron: fake.electron,
      preload: "/tmp/cua-mini-hud-preload.cjs",
      platform: "darwin",
      handlers: {
        onPause: () => { void feed.pause(); },
        onResume: () => { void feed.resume(); },
        onTakeOver: () => { void feed.takeOver(); },
        onStop: () => { void feed.stopAll(); },
      },
    });

    feed = new ComputerUseHostFeed({
      connect: () => {
        socket = {
          send(text: string) {
            const parsed = JSON.parse(text) as Record<string, unknown>;
            sentFrames.push(parsed);
            if (typeof parsed.reqId === "string") {
              socket.onmessage?.({
                data: JSON.stringify({ type: "command_result", reqId: parsed.reqId, ok: true }),
              });
            }
          },
          close() {},
          onopen: null,
          onmessage: null,
          onclose: null,
          onerror: null,
        };
        return socket;
      },
      onState: (state) => hud.update(state),
      focusTargetApp: (appName) => { focusedApps.push(appName); },
      now: () => 50_000,
    });

    // No main window exists; feed still connects directly to goat2-host
    feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "secret-token" });
    socket.onopen?.({});

    // Host reports active desktop CUA on Calculator
    socket.onmessage?.({
      data: JSON.stringify({
        type: "card_changed",
        subId: "cua-hud-cards",
        card: {
          id: "t-1",
          title: "Math task",
          status: "running",
          activeRunId: "run-1",
          archivedAt: null,
          updatedAt: "2026-12-02T12:00:00Z",
        },
      }),
    });
    // Host reports approved Calculator app + real desktop target_<hex> cursor
    socket.onmessage?.({
      data: JSON.stringify({
        type: "thread_event",
        subId: "cua-hud-thread:t-1",
        threadId: "t-1",
        line: {
          type: "request.opened",
          requestId: "cua_allow_calc",
          runId: "run-1",
          itemId: null,
          kind: "approval",
          computerUseApp: { app: "Calculator" },
          summary: "Allow GOAT to use Calculator",
        },
      }),
    });
    socket.onmessage?.({
      data: JSON.stringify({
        type: "thread_event",
        subId: "cua-hud-thread:t-1",
        threadId: "t-1",
        line: { type: "request.resolved", requestId: "cua_allow_calc", outcome: "accept" },
      }),
    });
    socket.onmessage?.({
      data: JSON.stringify({
        type: "agent_cursor",
        subId: "cua-hud-thread:t-1",
        threadId: "t-1",
        snapshot: {
          identity: {
            environmentId: "local",
            runId: "run-1",
            turnId: "turn-1",
            targetId: "target_0123456789abcdef0123456789abcdef",
            generation: 1,
            sequence: 1,
          },
          phase: "acting",
        },
      }),
    });
    await flushMicrotasks();

    assert.equal(hud.isVisible(), true);
    const win = fake.windows.at(-1)!;
    assert.equal(win.showInactiveCount, 1);
    assert.equal(win.focusCount, 0);

    // User clicks Take over on HUD while main window is still closed
    const trusted = { sender: win.webContents, senderFrame: win.webContents.mainFrame };
    fake.emitIpc(IPC_CHANNELS.CUA_MINI_HUD_ACTION, trusted, { kind: "take-over" });
    await flushMicrotasks();

    assert.deepEqual(focusedApps, ["Calculator"]);
    assert.equal(hud.isVisible(), true);
    assert.equal(hud.getState().phase, "paused");
    assert.equal(hud.getState().canResume, true);
    assert.ok(sentFrames.some((f) => f.type === "stop_computer_use"));

    // User clicks Stop -> emergency stop & HUD hides cleanly
    fake.emitIpc(IPC_CHANNELS.CUA_MINI_HUD_ACTION, trusted, { kind: "stop" });
    await flushMicrotasks();
    assert.equal(hud.isVisible(), false);

    feed.stop();
    hud.destroy();
  });

  it("WL-309: guards Linux capture-exclusion and Wayland placement (omits x/y, skips setBounds/drag and macOS workspace flags)", async () => {
    const macCaps = resolveMiniHudPlatformCapabilities("darwin", {});
    assert.equal(macCaps.captureExcluded, true);
    assert.equal(macCaps.programmaticPlacementSupported, true);
    assert.equal(macCaps.safeToDisplayFloating, true);

    const winCaps = resolveMiniHudPlatformCapabilities("win32", {});
    assert.equal(winCaps.captureExcluded, true);
    assert.equal(winCaps.programmaticPlacementSupported, true);
    assert.equal(winCaps.safeToDisplayFloating, true);

    const linuxX11Caps = resolveMiniHudPlatformCapabilities("linux", {
      XDG_SESSION_TYPE: "x11",
      DISPLAY: ":0",
    });
    assert.equal(linuxX11Caps.isWayland, false);
    assert.equal(linuxX11Caps.captureExcluded, false);
    assert.equal(linuxX11Caps.programmaticPlacementSupported, true);
    assert.equal(linuxX11Caps.safeToDisplayFloating, false);
    assert.ok(linuxX11Caps.diagnostic);

    const waylandCaps = resolveMiniHudPlatformCapabilities("linux", {
      XDG_SESSION_TYPE: "wayland",
      WAYLAND_DISPLAY: "wayland-0",
    });
    assert.equal(waylandCaps.isWayland, true);
    assert.equal(waylandCaps.captureExcluded, false);
    assert.equal(waylandCaps.programmaticPlacementSupported, false);
    assert.equal(waylandCaps.safeToDisplayFloating, false);
    assert.match(waylandCaps.diagnostic ?? "", /Wayland/i);

    // 1. requireCaptureExclusion:true on Linux refuses to show an unexcluded floating window
    const fakeGuarded = createFakeElectron();
    const guardedLogs: string[] = [];
    const guardedHud = new ComputerUseMiniHud({
      electron: fakeGuarded.electron,
      preload: "/tmp/cua-mini-hud-preload.cjs",
      platform: "linux",
      env: { XDG_SESSION_TYPE: "wayland", WAYLAND_DISPLAY: "wayland-0" },
      requireCaptureExclusion: true,
      handlers: { onPause() {}, onResume() {}, onTakeOver() {}, onStop() {} },
      log: (msg) => guardedLogs.push(msg),
    });
    guardedHud.update(makeActiveState());
    await flushMicrotasks();
    assert.equal(fakeGuarded.windows.length, 0);
    assert.equal(guardedHud.isVisible(), false);
    assert.equal(guardedHud.getCapabilities().captureExcluded, false);
    assert.ok(guardedLogs.some((m) => /Wayland|capture/i.test(m)));
    guardedHud.destroy();

    // 2. Wayland HUD when explicitly allowed omits x/y, skips workspace pinning, skips reclamp/drag placement
    const fakeWayland = createFakeElectron();
    const waylandHud = new ComputerUseMiniHud({
      electron: fakeWayland.electron,
      preload: "/tmp/cua-mini-hud-preload.cjs",
      platform: "linux",
      env: { XDG_SESSION_TYPE: "wayland", WAYLAND_DISPLAY: "wayland-0" },
      handlers: { onPause() {}, onResume() {}, onTakeOver() {}, onStop() {} },
    });
    waylandHud.update(makeActiveState());
    await flushMicrotasks();
    assert.equal(fakeWayland.windows.length, 1);
    const wlWin = fakeWayland.windows[0]!;
    assert.equal("x" in wlWin.options, false);
    assert.equal("y" in wlWin.options, false);
    assert.equal(wlWin.workspacesCalls.length, 0);
    assert.equal(wlWin.contentProtectionCalls.length, 0);
    assert.equal(wlWin.setBoundsCalls.length, 0);
    const trusted = { sender: wlWin.webContents, senderFrame: wlWin.webContents.mainFrame };
    fakeWayland.emitIpc(IPC_CHANNELS.CUA_MINI_HUD_ACTION, trusted, { kind: "drag-delta", dx: 40, dy: -20 });
    assert.equal(wlWin.setPositionCalls.length, 0);
    assert.equal(wlWin.setBoundsCalls.length, 0);
    waylandHud.destroy();

    // 3. Linux X11 uses setVisibleOnAllWorkspaces without macOS-only skipTransformProcessType
    const fakeX11 = createFakeElectron();
    const x11Hud = new ComputerUseMiniHud({
      electron: fakeX11.electron,
      preload: "/tmp/cua-mini-hud-preload.cjs",
      platform: "linux",
      env: { XDG_SESSION_TYPE: "x11", DISPLAY: ":0" },
      handlers: { onPause() {}, onResume() {}, onTakeOver() {}, onStop() {} },
    });
    x11Hud.update(makeActiveState());
    await flushMicrotasks();
    const x11Win = fakeX11.windows[0]!;
    assert.equal(typeof x11Win.options.x, "number");
    assert.deepEqual(x11Win.workspacesCalls, [{ visible: true, options: { visibleOnFullScreen: true } }]);
    assert.equal(x11Win.contentProtectionCalls.length, 0);
    x11Hud.destroy();
  });
});


it("desktop startup ignores a stored enabled Mini-HUD preference and never constructs the HUD", () => {
  const source = readFileSync(new URL("../main.ts", import.meta.url), "utf8");
  const dir = mkdtempSync(join(homedir(), ".goat-mini-hud-test-"));
  try {
    const pref = join(dir, "cua-mini-hud-pref.json");
    writeMiniHudEnabledPref(pref, true);
    assert.equal(readMiniHudEnabledPref(pref), true);
    // These checks cover the production entry point rather than the unused, separately tested class.
    assert.doesNotMatch(source, /new\s+ComputerUseMiniHud\s*\(/);
    assert.doesNotMatch(source, /readMiniHudEnabledPref\s*\(/);
    assert.doesNotMatch(source, /new\s+ComputerUseHostFeed\s*\(/);
    assert.match(source, /CUA_MINI_HUD_GET_ENABLED,\s*\(\)\s*=>\s*false/);
    assert.match(source, /CUA_MINI_HUD_SET_ENABLED,\s*\(\)\s*=>\s*false/);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});
