// Regression tests for P1-4 deep-link OAuth gate in mainIpcHandlers.ts.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import ts from "typescript";
import { createAuthFlowActivationTracker, evaluateAuthCallbackGate } from "./app/oauthCallbackGate.ts";
import { isSameOriginRendererNavigation } from "./window/rendererNavigation.ts";

function loadCreateMainIpcHandlers() {
  const path = new URL("./mainIpcHandlers.ts", import.meta.url);
  const source = readFileSync(path, "utf8");
  const js = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const exports: Record<string, unknown> = {};
  const require = createRequire(import.meta.url);
  runInNewContext(js, {
    exports,
    process: { platform: "linux", env: {} },
    require: (id: string) => {
      if (id === "electron") {
        return {
          app: { setBadgeCount: () => undefined, getFileIcon: async () => ({}), isPackaged: true },
          BrowserWindow: { fromWebContents: () => null, getFocusedWindow: () => null },
          dialog: {},
          nativeImage: { createFromDataURL: () => ({ isEmpty: () => true }) },
          Notification: { isSupported: () => false },
          screen: { getDisplayMatching: () => ({ workArea: {} }), getAllDisplays: () => [] },
          shell: { openExternal: async () => undefined },
        };
      }
      return require(id);
    },
  });
  return exports.createMainIpcHandlers as typeof import("./mainIpcHandlers.ts").createMainIpcHandlers;
}

function makeHarness(options?: {
  readonly mainFrameUrl?: string;
  readonly windowPresent?: boolean;
  readonly windowLoaded?: boolean;
  readonly webContentsDestroyed?: boolean;
  readonly isVerifiedOAuthStartUrl?: (url: unknown) => boolean;
}) {
  const createMainIpcHandlers = loadCreateMainIpcHandlers();
  const applicationUrl = "goat2://app/";
  const logs: string[] = [];
  const loadedUrls: string[] = [];
  const pendingUrls: string[] = [];
  const openedExternal: unknown[] = [];
  let winPresent = options?.windowPresent ?? true;
  let winLoaded = options?.windowLoaded ?? true;
  let mainFrameUrl = options?.mainFrameUrl ?? "goat2://app/settings/channels";
  let wcDestroyed = options?.webContentsDestroyed ?? false;

  const fakeWin = {
    isDestroyed: () => false,
    isVisible: () => true,
    isMinimized: () => false,
    loadURL: async (u: string) => {
      loadedUrls.push(u);
    },
    webContents: {
      isDestroyed: () => wcDestroyed,
      getURL: () => mainFrameUrl,
      get mainFrame() {
        return { url: mainFrameUrl };
      },
      send: () => undefined,
    },
  };

  const isAppUrl = (url: string | undefined) =>
    url !== undefined && isSameOriginRendererNavigation({ applicationUrl, navigationUrl: url });

  const handlers = createMainIpcHandlers({
    trustedInvoke: () => true,
    log: (line) => logs.push(line),
    refreshApplicationMenu: () => undefined,
    syncTrayComputerUseFromSafety: () => undefined,
    desktopTray: () => undefined,
    updateTitles: () => undefined,
    supervisor: () => ({ state: {} as never }),
    permissionDock: () => ({ cancelPending: () => undefined, respond: () => undefined, listPending: () => [] } as never),
    promptBridge: () => ({ cancelPending: () => undefined } as never),
    localPreviewProtocol: () => ({ registerFile: async () => ({ url: "" }) } as never),
    externalLauncher: () => ({ getAvailableEditors: async () => [], openInEditor: async () => undefined, revealInFinder: async () => undefined } as never),
    lazy: () =>
      ({
        createAuthFlowActivationTracker,
        evaluateAuthCallbackGate,
        isVerifiedOAuthStartUrl: options?.isVerifiedOAuthStartUrl ?? (() => false),
      }) as never,
    powerGuard: () => ({ releaseOwner: () => undefined, set: () => undefined } as never),
    openExternalIfSafe: async (url) => {
      openedExternal.push(url);
      return true;
    },
    liveAppWindows: () => (winPresent ? [fakeWin as never] : []),
    isAppUrl,
    isAllowedSubframeUrl: () => false,
    mainWindow: () => (winPresent ? (fakeWin as never) : undefined),
    createWindow: () => fakeWin as never,
    windowLoader: () => ({
      setPendingUrl: (u) => pendingUrls.push(u),
      isLoaded: () => winLoaded,
      load: () => undefined,
    }),
    threadPopoutWindow: {} as never,
    revealReturn: () => undefined,
    reveal: () => undefined,
    exitFullscreen: () => undefined,
    subsystemsInstalled: () => true,
    applicationUrl,
    appUserModelId: "ai.trygoat.goat2",
    notificationIcon: undefined,
  });

  const trustedEvent = {
    sender: fakeWin.webContents,
    senderFrame: { url: mainFrameUrl },
  } as never;

  return {
    handlers,
    logs,
    loadedUrls,
    pendingUrls,
    openedExternal,
    trustedEvent,
    setWindowPresent: (v: boolean) => { winPresent = v; },
    setWindowLoaded: (v: boolean) => { winLoaded = v; },
    setMainFrameUrl: (u: string) => { mainFrameUrl = u; },
    setWebContentsDestroyed: (v: boolean) => { wcDestroyed = v; },
  };
}

describe("mainIpcHandlers OAuth deep-link gate (P1-4)", () => {
  const CALLBACK_URL = "goat2://oauth/callback?state=st_123&handoff=hd_456&platform=slack";
  const VERIFIED_SLACK_OAUTH_START =
    "https://slack.com/oauth/v2/authorize?client_id=123&state=st_123&redirect_uri=https%3A%2F%2Fchannels.trygoat.ai%2Fv1%2Fchannels%2Fslack%2Foauth%2Fcallback";

  it("fails closed on oauth_callback when window is absent or unloaded and no OAuth-start was armed", () => {
    const absent = makeHarness({ windowPresent: false });
    assert.equal(absent.handlers.openIncomingUrl(CALLBACK_URL), false);
    assert.deepEqual(absent.loadedUrls, []);
    assert.deepEqual(absent.pendingUrls, []);

    const unloaded = makeHarness({ windowPresent: true, windowLoaded: false });
    assert.equal(unloaded.handlers.openIncomingUrl(CALLBACK_URL), false);
    assert.deepEqual(unloaded.loadedUrls, []);
    assert.deepEqual(unloaded.pendingUrls, []);
  });

  it("does NOT let arbitrary openExternalIpc links arm the OAuth activation gate", async () => {
    const h = makeHarness({
      isVerifiedOAuthStartUrl: (u) => u === VERIFIED_SLACK_OAUTH_START,
    });
    for (const arbitraryUrl of [
      "https://github.com/goat-si/goat",
      "https://example.com/docs",
      "https://auth.trygoat.ai/device?code=ABCD",
      "https://slack.com/oauth/v2/authorize?state=st_1&redirect_uri=https://evil.example/cb",
    ]) {
      const ok = await h.handlers.openExternalIpc(h.trustedEvent, arbitraryUrl);
      assert.equal(ok, true);
      assert.equal(h.handlers.openIncomingUrl(CALLBACK_URL), false, `arbitrary link must not arm gate: ${arbitraryUrl}`);
    }
    assert.deepEqual(h.loadedUrls, []);
    assert.deepEqual(h.pendingUrls, []);
  });

  it("refuses forged /settings/channels#state=...&channel_oauth=... deep-link fallthrough", () => {
    const h = makeHarness();
    assert.equal(
      h.handlers.openIncomingUrl("goat2://app/settings/channels#state=forged&channel_oauth=evil"),
      false,
    );
    assert.deepEqual(h.loadedUrls, []);
    assert.deepEqual(h.pendingUrls, []);
  });

  it("arms on verified OAuth-start flow, preserves arming across unrelated opens, succeeds once, and rejects replay", async () => {
    const h = makeHarness({
      isVerifiedOAuthStartUrl: (u) => u === VERIFIED_SLACK_OAUTH_START,
    });
    assert.equal(await h.handlers.openExternalIpc(h.trustedEvent, VERIFIED_SLACK_OAUTH_START), true);
    // Opening an unrelated link must not clobber the existing arming.
    assert.equal(await h.handlers.openExternalIpc(h.trustedEvent, "https://example.com/help"), true);
    assert.equal(h.handlers.openIncomingUrl(CALLBACK_URL), true);
    assert.deepEqual(h.loadedUrls, [
      "goat2://app/settings/channels#state=st_123&channel_oauth=hd_456&platform=slack",
    ]);
    // Replay must fail closed.
    assert.equal(h.handlers.openIncomingUrl(CALLBACK_URL), false);
    assert.equal(h.loadedUrls.length, 1);
  });

  it("allows genuinely armed oauth_callback even if window closed before return, but refuses live off-origin window", async () => {
    const closedAfterArm = makeHarness({
      isVerifiedOAuthStartUrl: (u) => u === VERIFIED_SLACK_OAUTH_START,
    });
    assert.equal(await closedAfterArm.handlers.openExternalIpc(closedAfterArm.trustedEvent, VERIFIED_SLACK_OAUTH_START), true);
    closedAfterArm.setWindowPresent(false);
    assert.equal(closedAfterArm.handlers.openIncomingUrl(CALLBACK_URL), true);
    assert.deepEqual(closedAfterArm.pendingUrls, [
      "goat2://app/settings/channels#state=st_123&channel_oauth=hd_456&platform=slack",
    ]);

    const navigatedOffOrigin = makeHarness({
      isVerifiedOAuthStartUrl: (u) => u === VERIFIED_SLACK_OAUTH_START,
    });
    assert.equal(await navigatedOffOrigin.handlers.openExternalIpc(navigatedOffOrigin.trustedEvent, VERIFIED_SLACK_OAUTH_START), true);
    navigatedOffOrigin.setMainFrameUrl("https://evil.example/phish");
    assert.equal(navigatedOffOrigin.handlers.openIncomingUrl(CALLBACK_URL), false);
    assert.deepEqual(navigatedOffOrigin.loadedUrls, []);
  });
});
