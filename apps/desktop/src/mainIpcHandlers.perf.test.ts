// Regression tests for mainIpcHandlers.ts native menu/tray/badge deduplication.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import ts from "typescript";
import { isSameOriginRendererNavigation } from "./window/rendererNavigation.ts";

function loadHandlersModule(platform: NodeJS.Platform) {
  const path = new URL("./mainIpcHandlers.ts", import.meta.url);
  const source = readFileSync(path, "utf8");
  const js = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const exports: Record<string, unknown> = {};
  const require = createRequire(import.meta.url);
  const badgeCounts: number[] = [];
  const createdDataUrls: string[] = [];
  runInNewContext(js, {
    exports,
    process: { platform, env: {} },
    require: (id: string) => {
      if (id === "electron") {
        return {
          app: {
            setBadgeCount: (count: number) => void badgeCounts.push(count),
            getFileIcon: async () => ({}),
            isPackaged: true,
          },
          BrowserWindow: { fromWebContents: () => null, getFocusedWindow: () => null },
          dialog: {},
          nativeImage: {
            createFromDataURL: (url: string) => {
              createdDataUrls.push(url);
              return { isEmpty: () => false, url };
            },
          },
          Notification: { isSupported: () => false },
          screen: { getDisplayMatching: () => ({ workArea: {} }), getAllDisplays: () => [] },
          shell: { openExternal: async () => undefined },
        };
      }
      return require(id);
    },
  });
  return {
    createMainIpcHandlers: exports.createMainIpcHandlers as typeof import("./mainIpcHandlers.ts").createMainIpcHandlers,
    badgeCounts,
    createdDataUrls,
  };
}

function makeFakeWindow(url = "goat2://app/") {
  const overlays: Array<{ icon: unknown; description: string }> = [];
  return {
    overlays,
    win: {
      isDestroyed: () => false,
      isVisible: () => true,
      isMinimized: () => false,
      setOverlayIcon: (icon: unknown, description: string) => void overlays.push({ icon, description }),
      webContents: {
        isDestroyed: () => false,
        getURL: () => url,
        mainFrame: { url },
        send: () => undefined,
      },
    },
  };
}

function makeHarness(platform: NodeJS.Platform) {
  const { createMainIpcHandlers, badgeCounts, createdDataUrls } = loadHandlersModule(platform);
  const applicationUrl = "goat2://app/";
  const windows = [makeFakeWindow()];
  let menuRefreshes = 0;
  let traySyncs = 0;
  let trayRefreshes = 0;
  let titleUpdates = 0;

  const handlers = createMainIpcHandlers({
    trustedInvoke: () => true,
    log: () => undefined,
    refreshApplicationMenu: () => void (menuRefreshes += 1),
    syncTrayComputerUseFromSafety: () => void (traySyncs += 1),
    desktopTray: () => ({ refresh: () => void (trayRefreshes += 1) }) as never,
    updateTitles: () => void (titleUpdates += 1),
    supervisor: () => ({ state: {} as never }),
    permissionDock: () => ({ cancelPending: () => undefined, respond: () => undefined, listPending: () => [] } as never),
    promptBridge: () => ({ cancelPending: () => undefined } as never),
    localPreviewProtocol: () => ({ registerFile: async () => ({ url: "" }) } as never),
    externalLauncher: () => ({ getAvailableEditors: async () => [], openInEditor: async () => undefined, revealInFinder: async () => undefined } as never),
    lazy: () => ({}) as never,
    powerGuard: () => ({ releaseOwner: () => undefined, set: () => undefined } as never),
    openExternalIfSafe: async () => true,
    liveAppWindows: () => windows.map((entry) => entry.win as never),
    isAppUrl: (url) => url !== undefined && isSameOriginRendererNavigation({ applicationUrl, navigationUrl: url }),
    isAllowedSubframeUrl: () => false,
    mainWindow: () => windows[0]?.win as never,
    createWindow: () => windows[0]?.win as never,
    windowLoader: () => ({ setPendingUrl: () => undefined, isLoaded: () => true, load: () => undefined }),
    threadPopoutWindow: {} as never,
    revealReturn: () => undefined,
    reveal: () => undefined,
    exitFullscreen: () => undefined,
    subsystemsInstalled: () => true,
    applicationUrl,
    appUserModelId: "ai.trygoat.goat2",
    notificationIcon: undefined,
  });

  const event = {
    sender: windows[0]!.win.webContents,
    senderFrame: windows[0]!.win.webContents.mainFrame,
  } as never;

  return {
    handlers,
    event,
    windows,
    badgeCounts,
    createdDataUrls,
    counts: () => ({ menuRefreshes, traySyncs, trayRefreshes, titleUpdates }),
  };
}

describe("mainIpcHandlers menu, tray, and badge deduplication", () => {
  it("skips rebuilding native menu, tray, and window titles when ui strings are unchanged", () => {
    const h = makeHarness("darwin");
    const koPayload = { locale: "ko", strings: { file: "파일", ok: "확인" } };
    const enPayload = { locale: "en", strings: { file: "File", ok: "OK" } };

    try {
      h.handlers.onUiStrings(h.event, koPayload);
      assert.deepEqual(h.counts(), { menuRefreshes: 1, traySyncs: 1, trayRefreshes: 1, titleUpdates: 1 });

      // Re-sending the identical catalog (e.g., from a popout window or React re-render) is a no-op.
      h.handlers.onUiStrings(h.event, { locale: "ko", strings: { file: "파일", ok: "확인" } });
      assert.deepEqual(h.counts(), { menuRefreshes: 1, traySyncs: 1, trayRefreshes: 1, titleUpdates: 1 });

      // Changing the catalog triggers a fresh rebuild once.
      h.handlers.onUiStrings(h.event, enPayload);
      assert.deepEqual(h.counts(), { menuRefreshes: 2, traySyncs: 2, trayRefreshes: 2, titleUpdates: 2 });
    } finally {
      h.handlers.onUiStrings(h.event, { locale: "en", strings: {} });
    }
  });

  it("deduplicates POSIX dock badge count updates", () => {
    const h = makeHarness("darwin");
    h.handlers.setNotificationBadge(h.event, { count: 3 });
    h.handlers.setNotificationBadge(h.event, { count: 3 });
    h.handlers.setNotificationBadge(h.event, { count: 0 });
    h.handlers.setNotificationBadge(h.event, { count: 0 });
    assert.deepEqual(h.badgeCounts, [3, 0]);
  });

  it("deduplicates Windows overlay decoding while still applying the current badge to newly opened windows", () => {
    const h = makeHarness("win32");
    const pngA = "data:image/png;base64,AAAA";
    const pngB = "data:image/png;base64,BBBB";

    h.handlers.setNotificationBadge(h.event, { count: 2, image: pngA });
    assert.equal(h.createdDataUrls.length, 1);
    assert.equal(h.windows[0]!.overlays.length, 1);

    // Identical badge with no new windows does not re-decode PNG or call setOverlayIcon.
    h.handlers.setNotificationBadge(h.event, { count: 2, image: pngA });
    assert.equal(h.createdDataUrls.length, 1);
    assert.equal(h.windows[0]!.overlays.length, 1);

    // Opening a new window still receives the current badge without touching the existing window.
    const popout = makeFakeWindow("goat2://app/threads/t1");
    h.windows.push(popout);
    h.handlers.setNotificationBadge(h.event, { count: 2, image: pngA });
    assert.equal(h.createdDataUrls.length, 2);
    assert.equal(h.windows[0]!.overlays.length, 1);
    assert.equal(popout.overlays.length, 1);

    // Changing the badge updates every open window.
    h.handlers.setNotificationBadge(h.event, { count: 5, image: pngB });
    assert.equal(h.createdDataUrls.length, 3);
    assert.equal(h.windows[0]!.overlays.length, 2);
    assert.equal(popout.overlays.length, 2);
  });
});
