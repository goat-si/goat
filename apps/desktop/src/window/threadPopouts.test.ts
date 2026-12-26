// Regression tests for threadPopouts.ts BrowserWindow navigation & subframe guards (#6835).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import ts from "typescript";
import { isSameOriginRendererNavigation } from "./rendererNavigation.ts";
import { isAllowedSubframeNavigation, loopbackHttpOriginFromWsUrl } from "./subframeNavigationPolicy.ts";

interface FakePopoutWindow {
  readonly listeners: Map<string, (...args: unknown[]) => void>;
  windowOpenHandler?: (details: Record<string, unknown>) => { action: string };
}

function loadInstallThreadPopouts() {
  const path = new URL("./threadPopouts.ts", import.meta.url);
  const source = readFileSync(path, "utf8");
  const js = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const created: FakePopoutWindow[] = [];
  const contextMenuCalls: Array<{ readonly win: unknown; readonly options: unknown }> = [];
  class FakeBrowserWindow {
    readonly webContents: Record<string, unknown>;
    constructor() {
      const listeners = new Map<string, (...args: unknown[]) => void>();
      const entry: FakePopoutWindow = { listeners };
      created.push(entry);
      this.webContents = {
        mainFrame: { url: "goat2://app/popout/thread/thr_1" },
        getURL: () => "goat2://app/popout/thread/thr_1",
        setWindowOpenHandler(handler: (details: Record<string, unknown>) => { action: string }) {
          entry.windowOpenHandler = handler;
        },
        on(event: string, listener: (...args: unknown[]) => void) {
          listeners.set(event, listener);
        },
        setZoomFactor: () => undefined,
        getZoomFactor: () => 1,
        zoomFactor: 1,
      };
    }
    on() { return this; }
    once() { return this; }
    isDestroyed() { return false; }
    isMinimized() { return false; }
    restore() { return undefined; }
    show() { return undefined; }
    focus() { return undefined; }
    close() { return undefined; }
    getBounds() { return { x: 0, y: 0, width: 560, height: 760 }; }
  }
  const exports: Record<string, unknown> = {};
  const require = createRequire(import.meta.url);
  runInNewContext(js, {
    exports,
    process: { platform: "linux", env: {} },
    setTimeout,
    clearTimeout,
    require: (id: string) => {
      if (id === "electron") {
        return {
          BrowserWindow: FakeBrowserWindow,
          nativeTheme: { shouldUseDarkColors: true },
          screen: { getAllDisplays: () => [{ id: 1, bounds: { x: 0, y: 0, width: 1440, height: 900 }, workArea: { x: 0, y: 0, width: 1440, height: 900 } }] },
        };
      }
      if (id.includes("guestContextMenu")) {
        return {
          installAppWindowContextMenu: (win: unknown, _log: unknown, options: unknown) => {
            contextMenuCalls.push({ win, options });
          },
        };
      }
      return require(id);
    },
  });
  return {
    installThreadPopouts: exports.installThreadPopouts as typeof import("./threadPopouts.ts").installThreadPopouts,
    created,
    contextMenuCalls,
  };
}

describe("threadPopouts subframe navigation guard (#6835)", () => {
  it("allows exact trusted sandbox shells and local host render routes in popout subframes while blocking untrusted subframes and redirects", () => {
    const { installThreadPopouts, created, contextMenuCalls } = loadInstallThreadPopouts();
    const applicationUrl = "goat2://app/";
    const hostHttpOrigin = loopbackHttpOriginFromWsUrl("ws://127.0.0.1:3873/ws");
    const isAppUrl = (url: string | undefined) =>
      url !== undefined && isSameOriginRendererNavigation({ applicationUrl, navigationUrl: url });
    const isAllowedSubframeUrl = (url: string | undefined) =>
      url !== undefined && isAllowedSubframeNavigation({ applicationUrl, navigationUrl: url, hostHttpOrigin });

    const logs: string[] = [];
    const openedExternal: unknown[] = [];
    const openedApp: string[] = [];
    const popouts = installThreadPopouts({
      preload: "/app/preload.cjs",
      windowBackgroundFile: "/tmp/nonexistent-bg.json",
      safeMode: true,
      isQuittingForUpdate: () => false,
      zoom: () => undefined,
      applicationUrl,
      isAppUrl,
      isAllowedSubframeUrl,
      openExternalIfSafe: async (url) => {
        openedExternal.push(url);
        return true;
      },
      openAppUrl: (url) => openedApp.push(url),
      log: (line) => logs.push(line),
      mainWindow: () => undefined,
      secretCapture: { register: () => undefined },
      load: () => undefined,
      onClosed: () => undefined,
    });

    assert.deepEqual(popouts.open({ threadId: "thr_1", machineId: null }), { ok: true, focused: false });
    assert.equal(created.length, 1);
    const win = created[0]!;
    const willFrameNavigate = win.listeners.get("will-frame-navigate");
    const willRedirect = win.listeners.get("will-redirect");
    const willNavigate = win.listeners.get("will-navigate");
    assert.equal(typeof willFrameNavigate, "function");
    assert.equal(typeof willRedirect, "function");
    assert.equal(typeof willNavigate, "function");

    // 1. Exact sandbox shells and local host render routes are allowed in popout subframes.
    for (const allowedUrl of [
      "goat2://app/live-visual-shell.html#goat-theme=%7B%7D",
      "goat2://app/live-visual-shell.html?compact=1#goat-theme=%7B%7D",
      "goat2://app/doc-viewer-shell.html#0123456789abcdef0123456789abcdef",
      "goat2://app/artifact-shell.html",
      "http://127.0.0.1:3873/api/assets/tok-1/page.html#goat-theme=%7B%7D",
      "http://127.0.0.1:3873/api/artifacts/render/tok-1/index.html",
      "about:srcdoc",
    ]) {
      let prevented = false;
      willFrameNavigate?.({ preventDefault: () => { prevented = true; }, isMainFrame: false, url: allowedUrl });
      assert.equal(prevented, false, `popout subframe guard must allow ${allowedUrl}`);
    }
    assert.equal(logs.length, 0);

    // 2. Untrusted/external/variant subframe URLs are blocked and logged.
    for (const blockedUrl of [
      "https://evil.example/",
      "https://evil.example/live-visual-shell.html",
      "goat2://app/LIVE-VISUAL-SHELL.HTML",
      "goat2://app/%6cive-visual-shell.html",
      "http://127.0.0.1:9999/api/assets/tok-1",
      "http://127.0.0.1:3873/health",
    ]) {
      let prevented = false;
      willFrameNavigate?.({ preventDefault: () => { prevented = true; }, isMainFrame: false, url: blockedUrl });
      assert.equal(prevented, true, `popout subframe guard must block ${blockedUrl}`);
    }
    assert.equal(logs.length, 6);

    // 3. Top-level navigation and redirects to /live-visual-shell.html remain blocked.
    let topPrevented = false;
    willNavigate?.({ preventDefault: () => { topPrevented = true; }, isMainFrame: true }, "goat2://app/live-visual-shell.html");
    assert.equal(topPrevented, true);

    let redirectPrevented = false;
    willRedirect?.({ preventDefault: () => { redirectPrevented = true; }, isMainFrame: false }, "goat2://app/live-visual-shell.html");
    assert.equal(redirectPrevented, true);

    // 4. All window.open calls (including Electron HandlerDetails with no frame/userGesture fields) are denied cleanly
    // without calling openExternalIfSafe (P2-8).
    const openVerdict = win.windowOpenHandler?.({
      url: "https://evil.example/",
      disposition: "foreground-tab",
    });
    assert.equal(openVerdict?.action, "deny");
    assert.equal(openedExternal.includes("https://evil.example/"), false);
    assert.deepEqual(openedApp, []);

    // 5. Popout window installs app-window context menu (#6817).
    assert.equal(contextMenuCalls.length, 1);
    assert.equal((contextMenuCalls[0]?.options as { isAppUrl?: unknown })?.isAppUrl, isAppUrl);
  });
});
