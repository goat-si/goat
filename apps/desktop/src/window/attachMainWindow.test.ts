// Regression tests for attachPreviewWebviews: main-window registration order, partition guard, and main.ts wiring.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import ts from "typescript";

interface LoadedAttachMainWindow {
  readonly displayBounds: typeof import("./attachMainWindow.ts").displayBounds;
  readonly attachMainWindowNavigation: (
    win: unknown,
    deps: {
      readonly isAppUrl: (url: string | undefined) => boolean;
      readonly isAllowedSubframeUrl?: (url: string | undefined) => boolean;
      readonly openExternalIfSafe: (url: unknown) => Promise<boolean>;
      readonly log: (line: string) => void;
    },
  ) => void;
  readonly attachPreviewWebviews: (
    win: unknown,
    deps: {
      readonly guestPreload: string;
      readonly log: (line: string) => void;
      readonly browserSessions: {
        isPartition(partition: string): boolean;
        getSessionByPartition(partition: string): unknown;
      };
      readonly installGuestContextMenu: (win: unknown, contents: unknown, log: (line: string) => void) => void;
      readonly previewManager: {
        setMainWindow(win: unknown): void;
        prepareWebview(contents: unknown): void | Promise<void>;
      };
      readonly docViewer?: () => unknown;
      readonly trackGuestFullscreen?: (guest: unknown) => void;
    },
  ) => void;
}

function loadAttachMainWindow(displays: Electron.Display[] = [], platform = process.platform): LoadedAttachMainWindow {
  const path = new URL("./attachMainWindow.ts", import.meta.url);
  const source = readFileSync(path, "utf8");
  const js = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const exports: Record<string, unknown> = {};
  const require = createRequire(import.meta.url);
  runInNewContext(js, {
    exports,
    process: { platform },
    setTimeout,
    clearTimeout,
    require: (id: string) =>
      id === "electron" ? { screen: { getAllDisplays: () => displays, getPrimaryDisplay: () => displays.at(-1) } } : require(id),
  });
  return exports as unknown as LoadedAttachMainWindow;
}

describe("attachPreviewWebviews", () => {
  it("registers the main window with previewManager before attaching webview listeners and forwards prepareWebview", () => {
    const { attachPreviewWebviews } = loadAttachMainWindow();
    const order: string[] = [];
    const listeners = new Map<string, (...args: unknown[]) => void>();
    const win = {
      webContents: {
        on(event: string, listener: (...args: unknown[]) => void) {
          order.push(`on:${event}`);
          listeners.set(event, listener);
        },
      },
    };
    const logs: string[] = [];
    const contextMenuCalls: Array<{ readonly win: unknown; readonly contents: unknown }> = [];
    const prepared: unknown[] = [];
    const setMainWindows: unknown[] = [];
    const fullscreenTracked: unknown[] = [];

    attachPreviewWebviews(win, {
      guestPreload: "/app/guest-preload.cjs",
      log: (line) => logs.push(line),
      browserSessions: {
        isPartition: (partition) => partition === "persist:browser-1",
        getSessionByPartition: (partition) => (partition === "persist:browser-1" ? {} : undefined),
      },
      installGuestContextMenu: (owner, contents) => {
        contextMenuCalls.push({ win: owner, contents });
      },
      previewManager: {
        setMainWindow: (target) => {
          order.push("setMainWindow");
          setMainWindows.push(target);
        },
        prepareWebview: (contents) => {
          prepared.push(contents);
        },
      },
      trackGuestFullscreen: (guest) => fullscreenTracked.push(guest),
    });

    assert.deepEqual(setMainWindows, [win]);
    assert.deepEqual(order, ["setMainWindow", "on:will-attach-webview", "on:did-attach-webview"]);

    const willAttach = listeners.get("will-attach-webview");
    assert.equal(typeof willAttach, "function");

    let denied = false;
    const deniedPrefs: Record<string, unknown> = {};
    willAttach?.({ preventDefault: () => (denied = true) }, deniedPrefs, { partition: "persist:other" });
    assert.equal(denied, true);
    assert.equal(logs.length, 1);

    let allowedDenied = false;
    const allowedPrefs: Record<string, unknown> = {};
    willAttach?.({ preventDefault: () => (allowedDenied = true) }, allowedPrefs, {
      partition: "persist:browser-1",
      src: "https://example.com/",
    });
    assert.equal(allowedDenied, false);
    assert.deepEqual(allowedPrefs, {
      preload: "/app/guest-preload.cjs",
      backgroundThrottling: true,
      sandbox: true,
      nodeIntegration: false,
      nodeIntegrationInSubFrames: false,
      contextIsolation: true,
      webSecurity: true,
      allowRunningInsecureContent: false,
      disableHtmlFullscreenWindowResize: true,
      navigateOnDragDrop: false,
    });

    let badSrcDenied = false;
    willAttach?.({ preventDefault: () => (badSrcDenied = true) }, {}, {
      partition: "persist:browser-1",
      src: "file:///etc/passwd",
    });
    assert.equal(badSrcDenied, true);

    const didAttach = listeners.get("did-attach-webview");
    assert.equal(typeof didAttach, "function");
    const guestContents = { id: 42 };
    didAttach?.({}, guestContents);
    assert.deepEqual(contextMenuCalls, [{ win, contents: guestContents }]);
    assert.deepEqual(prepared, [guestContents]);
    assert.deepEqual(fullscreenTracked, [guestContents], "every browser tab guest is tracked for the goat:// fullscreen exit");
  });

  it("routes the document viewer partition through its own gate, never the browser preload or tab hooks", () => {
    const { attachPreviewWebviews } = loadAttachMainWindow();
    const listeners = new Map<string, (...args: unknown[]) => void>();
    const win = { webContents: { id: 1, on: (event: string, listener: (...args: unknown[]) => void) => void listeners.set(event, listener) } };
    const admitted: Array<{ readonly ownerId: number; readonly params: Record<string, unknown> }> = [];
    const claimed: unknown[] = [];
    const contextMenus: unknown[] = [];
    const prepared: unknown[] = [];
    let gate: { admit: (...args: never[]) => boolean; claim: (...args: never[]) => boolean } | undefined;
    attachPreviewWebviews(win, {
      guestPreload: "/app/guest-preload.cjs",
      log: () => undefined,
      browserSessions: { isPartition: () => true, getSessionByPartition: () => ({}) },
      installGuestContextMenu: (_owner, contents) => void contextMenus.push(contents),
      previewManager: { setMainWindow: () => undefined, prepareWebview: (contents) => void prepared.push(contents) },
      docViewer: () => gate,
    } as Parameters<LoadedAttachMainWindow["attachPreviewWebviews"]>[1]);
    const willAttach = listeners.get("will-attach-webview");
    const didAttach = listeners.get("did-attach-webview");

    // Before the subsystems exist there is no gate: the viewer webview is refused.
    let refused = false;
    willAttach?.({ preventDefault: () => (refused = true) }, {}, { partition: "goat2-doc-viewer-isolated", src: "goat2-doc-viewer://doc/x" });
    assert.equal(refused, true);

    let admit = true;
    gate = {
      admit: ((ownerId: number, _prefs: Record<string, unknown>, params: Record<string, unknown>) => {
        admitted.push({ ownerId, params });
        return admit;
      }) as never,
      claim: ((_ownerId: number, guest: { readonly viewer?: boolean }) => {
        claimed.push(guest);
        return guest.viewer === true;
      }) as never,
    };
    const prefs: Record<string, unknown> = {};
    let denied = false;
    willAttach?.({ preventDefault: () => (denied = true) }, prefs, { partition: "goat2-doc-viewer-isolated", src: "goat2-doc-viewer://doc/x" });
    assert.equal(denied, false);
    assert.equal(prefs.preload, undefined, "the browser guest preload never reaches a document viewer");
    assert.deepEqual(admitted, [{ ownerId: 1, params: { partition: "goat2-doc-viewer-isolated", src: "goat2-doc-viewer://doc/x" } }]);
    admit = false;
    willAttach?.({ preventDefault: () => (denied = true) }, {}, { partition: "goat2-doc-viewer-isolated", src: "goat2-doc-viewer://doc/y" });
    assert.equal(denied, true);

    const viewerGuest = { id: 5, viewer: true };
    didAttach?.({}, viewerGuest);
    assert.deepEqual(contextMenus, []);
    assert.deepEqual(prepared, []);
    const tabGuest = { id: 6 };
    didAttach?.({}, tabGuest);
    assert.deepEqual(contextMenus, [tabGuest]);
    assert.deepEqual(prepared, [tabGuest]);
    assert.deepEqual(claimed, [viewerGuest, tabGuest]);
  });

  it("wires previewManager into attachPreviewWebviews from main.ts createWindow", () => {
    const mainSource = readFileSync(new URL("../main.ts", import.meta.url), "utf8");
    const callMatch = mainSource.match(/attachPreviewWebviews\(\s*win\s*,\s*\{([\s\S]*?)\}\s*\);/u);
    assert.ok(callMatch !== null, "main.ts must call attachPreviewWebviews(win, { ... })");
    assert.match(
      callMatch[1] ?? "",
      /(?:^|[,{\s])previewManager(?:\s*,|\s*:|\s*$)/u,
      "main.ts must pass previewManager directly to attachPreviewWebviews so setMainWindow(win) runs",
    );
  });

  it("allows trusted sandbox shell subframes on main windows while blocking top-level, redirect, and external subframe navigations (#6835)", () => {
    const { attachMainWindowNavigation } = loadAttachMainWindow();
    const listeners = new Map<string, (...args: unknown[]) => void>();
    let windowOpenHandler: ((details: Record<string, unknown>) => { action: string }) | undefined;
    const win = {
      on: () => undefined,
      webContents: {
        mainFrame: { url: "goat2-nightly://app/threads/t1" },
        getURL: () => "goat2-nightly://app/threads/t1",
        setWindowOpenHandler(handler: (details: Record<string, unknown>) => { action: string }) {
          windowOpenHandler = handler;
        },
        on(event: string, listener: (...args: unknown[]) => void) {
          listeners.set(event, listener);
        },
      },
    };
    const opened: unknown[] = [];
    const logs: string[] = [];
    const applicationUrl = "goat2-nightly://app/";
    const isAppUrl = (url: string | undefined) =>
      url !== undefined &&
      url.startsWith("goat2-nightly://app/") &&
      !url.startsWith("goat2-nightly://app/live-visual-shell.html") &&
      !url.startsWith("goat2-nightly://app/artifact-shell.html");
    const isAllowedSubframeUrl = (url: string | undefined) =>
      url !== undefined &&
      (url.startsWith("goat2-nightly://app/live-visual-shell.html") ||
        url.startsWith("goat2-nightly://app/artifact-shell.html") ||
        url.startsWith("http://127.0.0.1:3873/api/assets/") ||
        url.startsWith("http://127.0.0.1:3873/api/artifacts/render/"));

    attachMainWindowNavigation(win, {
      isAppUrl,
      isAllowedSubframeUrl,
      openExternalIfSafe: async (url) => {
        opened.push(url);
        return true;
      },
      log: (line) => logs.push(line),
    });

    const willFrameNavigate = listeners.get("will-frame-navigate");
    const willNavigate = listeners.get("will-navigate");
    const willRedirect = listeners.get("will-redirect");
    assert.equal(typeof willFrameNavigate, "function");
    assert.equal(typeof willNavigate, "function");
    assert.equal(typeof willRedirect, "function");
    assert.equal(typeof windowOpenHandler, "function");

    // 1. Live visual shell, artifact shell, html.render asset, and HTML Artifact Preview iframes are allowed in subframes.
    for (const allowedSubframeUrl of [
      `${applicationUrl}live-visual-shell.html?compact=1#goat-theme=%7B%7D`,
      `${applicationUrl}artifact-shell.html`,
      "http://127.0.0.1:3873/api/assets/tok-1/page.html#goat-theme=%7B%7D",
      "http://127.0.0.1:3873/api/artifacts/render/tok-1/index.html",
    ]) {
      let prevented = false;
      willFrameNavigate?.({
        preventDefault: () => { prevented = true; },
        isMainFrame: false,
        url: allowedSubframeUrl,
      });
      assert.equal(prevented, false, `main window subframe must allow ${allowedSubframeUrl}`);
    }

    // 2. External subframe navigation remains blocked.
    let subExternalPrevented = false;
    willFrameNavigate?.({
      preventDefault: () => { subExternalPrevented = true; },
      isMainFrame: false,
      url: "https://evil.example/live-visual-shell.html",
    });
    assert.equal(subExternalPrevented, true);

    // 3. Top-level navigation to /live-visual-shell.html or /api/artifacts/render/... remains blocked.
    for (const blockedTopUrl of [
      `${applicationUrl}live-visual-shell.html`,
      "http://127.0.0.1:3873/api/artifacts/render/tok-1/index.html",
    ]) {
      let topPrevented = false;
      willNavigate?.({ preventDefault: () => { topPrevented = true; } }, blockedTopUrl);
      assert.equal(topPrevented, true, `main window top-level must block ${blockedTopUrl}`);
    }

    // 4. Redirect to /live-visual-shell.html or /api/artifacts/render/... (main or subframe) remains blocked.
    for (const blockedRedirectUrl of [
      `${applicationUrl}live-visual-shell.html`,
      "http://127.0.0.1:3873/api/artifacts/render/tok-1/index.html",
    ]) {
      let redirectPrevented = false;
      willRedirect?.(
        { preventDefault: () => { redirectPrevented = true; }, isMainFrame: false },
        blockedRedirectUrl,
      );
      assert.equal(redirectPrevented, true, `main window redirect must block ${blockedRedirectUrl}`);
    }

    // 5. All window.open calls (including Electron HandlerDetails with no frame/userGesture fields) are denied cleanly
    // without calling openExternalIfSafe (P2-8).
    const openVerdict = windowOpenHandler?.({
      url: "https://evil.example/",
      disposition: "foreground-tab",
    });
    assert.equal(openVerdict?.action, "deny");
    assert.equal(opened.includes("https://evil.example/"), false);
    const subframeOpenVerdict = windowOpenHandler?.({
      url: "https://evil.example/subframe",
      disposition: "new-window",
    });
    assert.equal(subframeOpenVerdict?.action, "deny");
    assert.equal(opened.includes("https://evil.example/subframe"), false);

    // 6. Verify main.ts wires isAllowedSubframeUrl into attachMainWindowNavigation and createMainIpcHandlers.
    const mainSource = readFileSync(new URL("../main.ts", import.meta.url), "utf8");
    assert.match(mainSource, /attachMainWindowNavigation\(\s*win\s*,\s*\{[^}]*isAllowedSubframeUrl[^}]*\}\s*\)/u);
    assert.match(mainSource, /createMainIpcHandlers\(\{[\s\S]*?isAllowedSubframeUrl/u);
  });
});

it("uses the primary Windows work area first and excludes reserved taskbar space", () => {
  const bounds = { x: 0, y: 0, width: 1280, height: 720 };
  const workArea = { ...bounds, y: 40, height: 680 };
  const other = { ...bounds, x: -1280 };
  const displays = [{ id: 1, bounds: other, workArea: other }, { id: 2, bounds, workArea }] as Electron.Display[];
  const { displayBounds } = loadAttachMainWindow(displays, "win32");
  assert.deepEqual([...displayBounds(assert.fail)], [workArea, other]);
});

it("skips duplicate window-bounds writes when bounds and maximized state have not changed", async () => {
  const { mkdtempSync, rmSync, statSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  const { join } = await import("node:path");
  const { EventEmitter } = await import("node:events");
  const dir = mkdtempSync(join(tmpdir(), "goat2-bounds-dedup-"));
  const stateFile = join(dir, "window-state.json");
  try {
    const path = new URL("./attachMainWindow.ts", import.meta.url);
    const source = readFileSync(path, "utf8");
    const js = ts.transpileModule(source, {
      compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
    }).outputText;
    const exports: Record<string, unknown> = {};
    const require = createRequire(import.meta.url);
    let writeCalls = 0;
    const realSettings = require("../settings/DesktopAppSettings.ts") as typeof import("../settings/DesktopAppSettings.ts");
    runInNewContext(js, {
      exports,
      process: { platform: "linux" },
      setTimeout,
      clearTimeout,
      require: (id: string) => {
        if (id === "electron") return { screen: { getAllDisplays: () => [], getPrimaryDisplay: () => ({}) } };
        if (id.includes("DesktopAppSettings")) {
          return {
            ...realSettings,
            writeMainWindowState: (file: string, state: import("../settings/DesktopAppSettings.ts").MainWindowState) => {
              writeCalls += 1;
              return realSettings.writeMainWindowState(file, state);
            },
          };
        }
        return require(id);
      },
    });
    const attachMainWindowBounds = exports.attachMainWindowBounds as typeof import("./attachMainWindow.ts").attachMainWindowBounds;
    let bounds = { x: 100, y: 120, width: 1200, height: 800 };
    const win = Object.assign(new EventEmitter(), {
      isDestroyed: () => false,
      isFullScreen: () => false,
      isMinimized: () => false,
      isMaximized: () => false,
      getBounds: () => bounds,
      getNormalBounds: () => bounds,
    });
    attachMainWindowBounds(win as never, { windowStateFile: stateFile, log: () => undefined, displayBounds: () => [] });
    win.emit("close");
    assert.equal(writeCalls, 1);
    assert.ok(statSync(stateFile).size > 0);
    // Repeated close/flush with identical bounds performs zero disk writes.
    win.emit("close");
    assert.equal(writeCalls, 1);
    // Changed bounds write again.
    bounds = { x: 140, y: 120, width: 1200, height: 800 };
    win.emit("close");
    assert.equal(writeCalls, 2);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
