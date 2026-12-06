import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import {
  createManagedPopupRegistry,
  createPreviewPopupLifecycle,
  decideBrowserWindowOpenRequest,
  previewWindowOpenAction,
  type ManagedPopupWindowOptions,
} from "./PopupLifecycle.ts";

interface FakeWebContents {
  id: number;
  url: string;
  destroyed: boolean;
  session: { readonly id: string };
  listeners: Map<string, Set<(...args: unknown[]) => void>>;
  windowOpenHandler?: (details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse;
  isDestroyed: () => boolean;
  getURL: () => string;
  on: (event: string, fn: (...args: unknown[]) => void) => void;
  once: (event: string, fn: (...args: unknown[]) => void) => void;
  off: (event: string, fn: (...args: unknown[]) => void) => void;
  emit: (event: string, ...args: unknown[]) => void;
  setWindowOpenHandler: (handler: (details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) => void;
  setIgnoreMenuShortcuts: (ignore: boolean) => void;
}

function makeFakeWebContents(id: number, initialUrl: string): FakeWebContents {
  const listeners = new Map<string, Set<(...args: unknown[]) => void>>();
  const wc: FakeWebContents = {
    id,
    url: initialUrl,
    destroyed: false,
    session: { id: "default-session" },
    listeners,
    isDestroyed: () => wc.destroyed,
    getURL: () => wc.url,
    on: (event, fn) => {
      let set = listeners.get(event);
      if (!set) {
        set = new Set();
        listeners.set(event, set);
      }
      set.add(fn);
    },
    once: (event, fn) => {
      const wrapped = (...args: unknown[]) => {
        wc.off(event, wrapped);
        fn(...args);
      };
      wc.on(event, wrapped);
    },
    off: (event, fn) => {
      listeners.get(event)?.delete(fn);
    },
    emit: (event, ...args) => {
      for (const fn of [...(listeners.get(event) ?? [])]) fn(...args);
    },
    setWindowOpenHandler: (handler) => {
      wc.windowOpenHandler = handler;
    },
    setIgnoreMenuShortcuts: () => undefined,
  };
  return wc;
}

describe("BD-210: decideBrowserWindowOpenRequest (Paseo classifier)", () => {
  it("classifies geometry/popup-feature requests and POST opens as popups", () => {
    assert.deepEqual(
      decideBrowserWindowOpenRequest({
        url: "https://postcode.map.daum.net/search",
        disposition: "new-window",
        frameName: "",
        features: "width=500,height=600",
        hasPostBody: false,
      }),
      { kind: "popup" },
    );
    assert.deepEqual(
      decideBrowserWindowOpenRequest({
        url: "https://accounts.kakao.com/login",
        disposition: "foreground-tab",
        frameName: "_blank",
        features: "",
        hasPostBody: true,
      }),
      { kind: "popup" },
    );
    assert.deepEqual(
      decideBrowserWindowOpenRequest({
        url: "https://postcode.map.daum.net/search",
        disposition: "new-window",
        frameName: "daum_postcode",
        features: "",
        hasPostBody: false,
      }),
      { kind: "popup" },
    );
  });

  it("routes disowned noopener links and ordinary tabs to workspace-tab, and denies unsafe schemes", () => {
    assert.deepEqual(
      decideBrowserWindowOpenRequest({
        url: "https://example.com/docs",
        disposition: "new-window",
        frameName: "named",
        features: "noopener,noreferrer",
        hasPostBody: false,
      }),
      { kind: "workspace-tab", url: "https://example.com/docs" },
    );
    assert.deepEqual(
      decideBrowserWindowOpenRequest({
        url: "https://example.com/article",
        disposition: "foreground-tab",
        frameName: "_blank",
        features: "",
        hasPostBody: false,
      }),
      { kind: "workspace-tab", url: "https://example.com/article" },
    );
    assert.deepEqual(
      decideBrowserWindowOpenRequest({
        url: "javascript:alert(1)",
        disposition: "new-window",
        frameName: "",
        features: "width=400,height=400",
        hasPostBody: false,
      }),
      { kind: "deny" },
    );
    assert.equal(
      previewWindowOpenAction({
        url: "https://example.com/docs",
        disposition: "new-window",
        frameName: "docs",
        features: "noopener",
      }),
      "new-tab",
    );
  });
});

describe("BD-210: createPreviewPopupLifecycle managed adoption & orphan cleanup", () => {
  it("uses Synara createWindow for agent/background tabs with show:false, preserves options.webContents, and registers with openerTabId", () => {
    const owner = makeFakeWebContents(10, "https://postcode.map.kakao.com/guide");
    const childWc = makeFakeWebContents(20, "https://postcode.map.daum.net/search");
    const registry = createManagedPopupRegistry();
    let revealed = false;
    let hostDestroyed = false;
    const receivedOptions: ManagedPopupWindowOptions[] = [];

    const lifecycle = createPreviewPopupLifecycle(owner as never, () => undefined, {
      openerTabId: "tab-opener-1",
      isAgentOrBackground: () => true,
      registry,
      createManagedHost: (options) => {
        receivedOptions.push(options);
        const wc = (options.webContents as unknown as FakeWebContents | undefined) ?? childWc;
        return {
          webContents: wc as never,
          show: () => {
            revealed = true;
          },
          destroy: () => {
            hostDestroyed = true;
            wc.destroyed = true;
            wc.emit("destroyed");
          },
          isDestroyed: () => hostDestroyed,
        };
      },
    });

    const response = lifecycle.open({
      url: "https://postcode.map.daum.net/search",
      disposition: "new-window",
      frameName: "daum_postcode",
      features: "width=500,height=600",
    } as never);

    assert.equal(response.action, "allow");
    assert.equal(response.overrideBrowserWindowOptions?.show, false);
    assert.equal(response.overrideBrowserWindowOptions?.focusable, false);
    assert.equal(typeof response.createWindow, "function");

    const createdWc = response.createWindow?.({
      ...response.overrideBrowserWindowOptions,
      webContents: childWc as never,
    } as ManagedPopupWindowOptions);
    assert.equal(createdWc, childWc, "must preserve Electron's options.webContents so window.opener/postMessage/POST survive");
    assert.equal(receivedOptions[0]?.show, false, "agent/background popup must never steal desktop focus");
    assert.equal(revealed, false);

    const listed = registry.listPopups("tab-opener-1");
    assert.equal(listed.length, 1);
    assert.equal(listed[0]?.openerTabId, "tab-opener-1");
    assert.equal(listed[0]?.hidden, true);
    assert.equal(listed[0]?.webContents, childWc as never);

    // User reveal works on demand without losing registry tracking
    listed[0]?.reveal();
    assert.equal(revealed, true);
    assert.equal(registry.getPopup(listed[0]!.tabId)?.hidden, false);

    // Explicit close destroys and unregisters from registry
    listed[0]?.close();
    assert.equal(hostDestroyed, true);
    assert.equal(registry.listPopups("tab-opener-1").length, 0);
  });

  it("closes unadopted child popups automatically on opener cross-origin did-navigate, while preserving adopted popups until dispose", () => {
    const owner = makeFakeWebContents(11, "https://postcode.map.kakao.com/guide");
    const childA = makeFakeWebContents(21, "https://postcode.map.daum.net/search");
    const childB = makeFakeWebContents(22, "https://postcode.map.daum.net/detail");
    const registry = createManagedPopupRegistry();
    const destroyedIds: number[] = [];

    const lifecycle = createPreviewPopupLifecycle(owner as never, () => undefined, {
      openerTabId: "tab-opener-2",
      isAgentOrBackground: () => true,
      registry,
      createManagedHost: (options) => {
        const wc = options.webContents as unknown as FakeWebContents;
        let dead = false;
        return {
          webContents: wc as never,
          destroy: () => {
            if (dead) return;
            dead = true;
            destroyedIds.push(wc.id);
            wc.destroyed = true;
            wc.emit("destroyed");
          },
          isDestroyed: () => dead,
        };
      },
    });

    const openA = lifecycle.open({ url: "https://postcode.map.daum.net/search", disposition: "new-window" } as never);
    assert.equal(openA.action, "allow");
    openA.createWindow?.({ ...openA.overrideBrowserWindowOptions, webContents: childA as never } as ManagedPopupWindowOptions);

    const openB = lifecycle.open({ url: "https://postcode.map.daum.net/detail", disposition: "new-window" } as never);
    assert.equal(openB.action, "allow");
    openB.createWindow?.({ ...openB.overrideBrowserWindowOptions, webContents: childB as never } as ManagedPopupWindowOptions);

    const popups = registry.listPopups("tab-opener-2");
    assert.equal(popups.length, 2);
    // Adopt popup B; leave popup A unadopted
    assert.equal(lifecycle.adoptPopup(popups[1]!.tabId), true);

    // Same-origin navigation keeps both popups alive
    owner.url = "https://postcode.map.kakao.com/guide/step2";
    owner.emit("did-navigate", {}, owner.url);
    assert.deepEqual(destroyedIds, []);
    assert.equal(registry.listPopups("tab-opener-2").length, 2);

    // Cross-origin navigation closes unadopted popup A immediately, leaving zero orphans
    owner.url = "https://namu.wiki/w/Main";
    owner.emit("did-navigate", {}, owner.url);
    assert.deepEqual(destroyedIds, [21]);
    assert.equal(registry.listPopups("tab-opener-2").length, 1);
    assert.equal(registry.listPopups("tab-opener-2")[0]?.webContents, childB as never);

    // Tab dispose closes remaining adopted popup B
    lifecycle.dispose();
    assert.deepEqual(destroyedIds, [21, 22]);
    assert.equal(registry.listPopups("tab-opener-2").length, 0);
  });

  it("also closes unadopted native BrowserWindow popups on cross-origin did-navigate (default did-create-window path)", () => {
    const owner = makeFakeWebContents(12, "https://postcode.map.kakao.com/guide");
    const popupWc = makeFakeWebContents(23, "https://postcode.map.daum.net/search");
    const registry = createManagedPopupRegistry();
    let closed = false;
    const destroy = mock.fn(() => {
      closed = true;
    });
    const popupWindow = {
      isDestroyed: () => closed,
      destroy,
      show: mock.fn(),
      once: mock.fn(),
      off: mock.fn(),
      webContents: popupWc,
    };

    const lifecycle = createPreviewPopupLifecycle(owner as never, () => undefined, {
      openerTabId: "tab-native-1",
      isAgentOrBackground: () => true,
      registry,
    });

    const res = lifecycle.open({ url: "https://postcode.map.daum.net/search", disposition: "new-window" } as never);
    assert.equal(res.action, "allow");
    assert.equal(res.overrideBrowserWindowOptions?.show, false);
    owner.emit("did-create-window", popupWindow);
    assert.equal(registry.listPopups("tab-native-1").length, 1);

    // Cross-origin navigation tears down the unadopted native popup window
    owner.url = "https://example.com/";
    owner.emit("did-navigate", {}, owner.url);
    assert.equal(destroy.mock.callCount(), 1);
    assert.equal(registry.listPopups("tab-native-1").length, 0);
  });

  it("R2 P1: createWindow deep-merges hardened webPreferences and re-enforces paintWhenInitiallyHidden while preserving options.webContents", () => {
    const owner = makeFakeWebContents(13, "https://postcode.map.kakao.com/guide");
    const childWc = makeFakeWebContents(24, "https://postcode.map.daum.net/search");
    const receivedOptions: ManagedPopupWindowOptions[] = [];

    const lifecycle = createPreviewPopupLifecycle(owner as never, () => undefined, {
      openerTabId: "tab-hardened-1",
      isAgentOrBackground: () => true,
      createManagedHost: (options) => {
        receivedOptions.push(options);
        let dead = false;
        return {
          webContents: (options.webContents ?? childWc) as never,
          destroy: () => {
            dead = true;
          },
          isDestroyed: () => dead,
        };
      },
    });

    const response = lifecycle.open({
      url: "https://postcode.map.daum.net/search",
      disposition: "new-window",
    } as never);
    assert.equal(response.action, "allow");

    const returnedWc = response.createWindow?.({
      show: true,
      focusable: true,
      paintWhenInitiallyHidden: false,
      webContents: childWc as never,
      webPreferences: {
        preload: "/attacker/preload.js",
        nodeIntegration: true,
        nodeIntegrationInSubFrames: true,
        nodeIntegrationInWorker: true,
        contextIsolation: false,
        sandbox: false,
        webviewTag: true,
      },
    } as ManagedPopupWindowOptions);

    assert.equal(returnedWc, childWc as never);
    const merged = receivedOptions[0];
    assert.equal(merged?.webContents, childWc as never);
    assert.equal(merged?.show, false);
    assert.equal(merged?.focusable, false);
    assert.equal(merged?.paintWhenInitiallyHidden, true);
    assert.equal(merged?.webPreferences?.preload, undefined);
    assert.equal(merged?.webPreferences?.nodeIntegration, false);
    assert.equal(merged?.webPreferences?.nodeIntegrationInSubFrames, false);
    assert.equal(merged?.webPreferences?.nodeIntegrationInWorker, false);
    assert.equal(merged?.webPreferences?.contextIsolation, true);
    assert.equal(merged?.webPreferences?.sandbox, true);
    assert.equal(merged?.webPreferences?.webviewTag, false);
    assert.equal(merged?.webPreferences?.session, owner.session as never);

    lifecycle.dispose();
  });
});
