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
  prependListener?: (event: string, fn: (...args: unknown[]) => void) => void;
  removeListener?: (event: string, fn: (...args: unknown[]) => void) => void;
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

describe("BD-210: decideBrowserWindowOpenRequest (window-open classifier)", () => {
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
  it("hosts only gesture-activated native popups without spending quota on denied requests", () => {
    const makeNativeContents = (id: number) => {
      const wc = makeFakeWebContents(id, "https://example.com/");
      wc.prependListener = wc.on;
      wc.removeListener = wc.off;
      return wc;
    };
    const owner = makeNativeContents(1);
    const host = mock.fn((options: ManagedPopupWindowOptions) => ({
      webContents: options.webContents!,
      destroy: () => undefined,
      isDestroyed: () => false,
    }));
    const lifecycle = createPreviewPopupLifecycle(owner as never, () => undefined, {
      createManagedHost: host,
    });
    const details = {
      url: "https://example.com/sign-in",
      disposition: "new-window",
      frameName: "sign-in",
      features: "width=400,height=300",
    } as const;
    const open = (source: FakeWebContents, child: FakeWebContents, activated: boolean) => {
      const request = { ...details, referrer: { url: source.url, policy: "default" as const } };
      const response = source === owner ? lifecycle.open(request) : source.windowOpenHandler!(request);
      assert.equal(response.action, "allow");
      const preventDefault = mock.fn();
      source.emit("-add-new-contents", { preventDefault }, child, request.disposition, activated);
      assert.equal(response.createWindow?.({ webContents: child } as never), child);
      assert.equal(preventDefault.mock.callCount(), activated ? 0 : 1);
    };

    for (let i = 0; i < 20; i++) open(owner, makeNativeContents(100 + i), false);
    assert.equal(host.mock.callCount(), 0);
    const activated = makeNativeContents(2);
    open(owner, activated, true);
    open(activated, makeNativeContents(3), false);
    assert.equal(host.mock.callCount(), 1);
    assert.equal(lifecycle.listPopups().length, 1);
    lifecycle.dispose();
    assert.equal(owner.listeners.get("-add-new-contents")?.size, 0);
    assert.equal(activated.listeners.get("-add-new-contents")?.size, 0);
  });

  it("keeps an agent-driven page's popup opened after an await, and again asks for a gesture once a person drives", () => {
    const owner = makeFakeWebContents(1, "https://example.com/");
    owner.prependListener = owner.on;
    owner.removeListener = owner.off;
    const host = mock.fn((options: ManagedPopupWindowOptions) => ({ webContents: options.webContents!, destroy: () => undefined, isDestroyed: () => false }));
    const humanTabs = new Set<string>();
    const lifecycle = createPreviewPopupLifecycle(owner as never, () => undefined, {
      openerTabId: "agent-tab",
      createManagedHost: host,
      isAgentOrBackground: () => true,
      isAgentDriven: (tabId) => !humanTabs.has(tabId),
      popupPreload: "/app/preview/popupPreload.cjs",
    });
    /** window.open() after an await: Chromium reports no user gesture. */
    const openWithoutGesture = (source: FakeWebContents, id: number) => {
      const child = makeFakeWebContents(id, "https://example.com/oauth");
      child.prependListener = child.on;
      child.removeListener = child.off;
      const request = { url: "https://example.com/oauth", disposition: "new-window", frameName: "oauth", features: "width=400", referrer: { url: source.url, policy: "default" } } as const;
      const response = source === owner ? lifecycle.open(request) : source.windowOpenHandler!(request);
      const preventDefault = mock.fn();
      source.emit("-add-new-contents", { preventDefault }, child, "new-window", false);
      response.createWindow?.({ webContents: child } as never);
      return { child, response, cancelled: preventDefault.mock.callCount() === 1 };
    };
    const first = openWithoutGesture(owner, 2);
    assert.equal(first.cancelled, false);
    assert.equal(lifecycle.listPopups().length, 1);
    assert.equal(host.mock.calls[0]?.arguments[0].show, false, "it opens hidden");
    const preferences = first.response.overrideBrowserWindowOptions?.webPreferences;
    assert.equal(preferences?.preload, "/app/preview/popupPreload.cjs");
    assert.deepEqual([preferences?.sandbox, preferences?.contextIsolation, preferences?.nodeIntegration], [true, true, false]);

    humanTabs.add("agent-tab:popup:1");
    assert.equal(openWithoutGesture(first.child, 3).cancelled, true, "the person took this popup");
    assert.equal(openWithoutGesture(owner, 4).cancelled, false);
    humanTabs.add("agent-tab");
    assert.equal(openWithoutGesture(owner, 5).cancelled, true);
    assert.equal(lifecycle.listPopups().length, 2);
    lifecycle.dispose();
  });

  it("gives an agent-driven page more live popups and says which limit refused the next one", () => {
    const openMany = (agentDriven: boolean) => {
      const owner = makeFakeWebContents(1, "https://example.com/");
      const refusals: Array<[string, string]> = [];
      let nextId = 10;
      const lifecycle = createPreviewPopupLifecycle(owner as never, () => undefined, {
        openerTabId: "tab",
        createManagedHost: () => ({ webContents: makeFakeWebContents(nextId++, "https://example.com/doc") as never, destroy: () => undefined, isDestroyed: () => false }),
        isAgentDriven: () => agentDriven,
        onLimitRefused: (tabId, limit) => refusals.push([tabId, limit]),
      });
      let opened = 0;
      const open = () => {
        const response = lifecycle.open({ url: "https://example.com/doc", disposition: "foreground-tab", frameName: "_blank", features: "", referrer: { url: owner.url, policy: "default" } });
        if (response.action === "allow") {
          opened += 1;
          response.createWindow?.({} as never);
        }
        return response.action;
      };
      while (open() === "allow");
      return { opened, refusals, lifecycle, open };
    };
    const person = openMany(false);
    assert.deepEqual([person.opened, person.refusals], [4, []]);
    const agent = openMany(true);
    assert.equal(agent.opened, 12);
    assert.deepEqual(agent.refusals, [["tab", "12 tabs and popups opened from this tab are still open"]]);
    agent.lifecycle.listPopups()[0]?.close();
    assert.equal(agent.open(), "allow", "closing one makes room");
    for (const each of [person, agent]) each.lifecycle.dispose();
  });

  it("uses createWindow for agent/background tabs with show:false, preserves options.webContents, and registers with openerTabId", () => {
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

  it("W9 P0-1: blocks agent popup window.open to IMDS/RFC1918/cross-origin loopback and enforces webRequest + navigation egress inside opened agent popups", async () => {
    type BeforeReqFn = (
      details: Partial<Electron.OnBeforeRequestListenerDetails>,
      cb: (response: Electron.CallbackResponse) => void,
    ) => void;
    type BeforeRedirFn = (details: Partial<Electron.OnBeforeRedirectListenerDetails>) => void;
    const hooks: { beforeRequest: BeforeReqFn | null; beforeRedirect: BeforeRedirFn | null } = {
      beforeRequest: null,
      beforeRedirect: null,
    };
    const sharedSession = {
      id: "agent-session",
      webRequest: {
        onBeforeRequest: (fn: BeforeReqFn | null) => { hooks.beforeRequest = fn; },
        onBeforeRedirect: (fn: BeforeRedirFn | null) => { hooks.beforeRedirect = fn; },
        onCompleted: () => {},
        onErrorOccurred: () => {},
      },
    };

    const owner = makeFakeWebContents(410, "https://public.attacker.example/app");
    owner.session = sharedSession;
    const childWc = makeFakeWebContents(420, "about:blank");
    childWc.session = sharedSession;
    const blocked: Array<{ url: string; reason: string }> = [];

    const lifecycle = createPreviewPopupLifecycle(owner as never, () => undefined, {
      openerTabId: "tab-agent-pop",
      isAgentOrBackground: () => true,
      isAgent: () => true,
      getAllowedLoopbackOrigin: () => null,
      egress: {
        lookup: async (host) =>
          host === "imds-popup.attacker.example"
            ? [{ address: "169.254.169.254", family: 4 }]
            : [{ address: "93.184.216.34", family: 4 }],
      },
      onEgressBlocked: (url, reason) => blocked.push({ url, reason }),
      createManagedHost: (options) => {
        const wc = (options.webContents as unknown as FakeWebContents | undefined) ?? childWc;
        let dead = false;
        return {
          webContents: wc as never,
          destroy: () => {
            dead = true;
            wc.destroyed = true;
            wc.emit("destroyed");
          },
          isDestroyed: () => dead,
        };
      },
    });

    // 1. Direct window.open to IMDS, RFC1918, or loopback from public agent tab is denied immediately.
    for (const target of [
      "http://169.254.169.254/latest/meta-data/",
      "http://10.0.0.1/admin",
      "http://127.0.0.1:3873/lifecycle/cua/events",
    ]) {
      const res = lifecycle.open({ url: target, disposition: "new-window", features: "width=400,height=400" } as never);
      assert.equal(res.action, "deny", `agent popup window.open(${target}) must be denied`);
    }

    // 2. Opening a blank/public popup attaches will-navigate, will-redirect, and session webRequest guards.
    const blankOpen = lifecycle.open({ url: "about:blank", disposition: "new-window", features: "width=400,height=400" } as never);
    assert.equal(blankOpen.action, "allow");
    blankOpen.createWindow?.({ ...blankOpen.overrideBrowserWindowOptions, webContents: childWc as never } as ManagedPopupWindowOptions);

    // Scripting popup.location = "http://169.254.169.254/" or "http://127.0.0.1:3873/" is prevented.
    for (const badNav of ["http://169.254.169.254/", "http://127.0.0.1:3873/"]) {
      const prevent = mock.fn();
      childWc.emit("will-navigate", { preventDefault: prevent }, badNav);
      assert.equal(prevent.mock.callCount(), 1, `popup will-navigate to ${badNav} must be blocked`);
    }

    // Subresource fetch, WebSocket, and DNS-resolving 302 inside the popup are cancelled via webRequest.
    const onBeforeRequest = hooks.beforeRequest;
    const onBeforeRedirect = hooks.beforeRedirect;
    assert.ok(onBeforeRequest);
    assert.ok(onBeforeRedirect);
    const runReq = (details: Partial<Electron.OnBeforeRequestListenerDetails>) =>
      new Promise<Electron.CallbackResponse>((resolve) => onBeforeRequest(details, resolve));

    const popupFetch = await runReq({
      id: 90,
      url: "http://169.254.169.254/latest/meta-data/",
      resourceType: "xhr",
      webContentsId: 420,
      initiatorOrigin: "https://public.attacker.example",
    });
    assert.equal(popupFetch.cancel, true);

    const popupWs = await runReq({
      id: 91,
      url: "ws://127.0.0.1:3873/ws",
      resourceType: "webSocket",
      webContentsId: 420,
      initiatorOrigin: "https://public.attacker.example",
    });
    assert.equal(popupWs.cancel, true);

    onBeforeRedirect({ id: 92, url: "https://public.attacker.example/r", redirectURL: "http://imds-popup.attacker.example/", webContentsId: 420 });
    const popupDns302 = await runReq({
      id: 92,
      url: "http://imds-popup.attacker.example/",
      resourceType: "mainFrame",
      webContentsId: 420,
    });
    assert.equal(popupDns302.cancel, true);

    // Nested popup from the popup to IMDS is also denied.
    assert.ok(childWc.windowOpenHandler);
    const nestedDenied = childWc.windowOpenHandler({
      url: "http://169.254.169.254/",
      disposition: "new-window",
      features: "width=300,height=300",
    } as never);
    assert.equal(nestedDenied.action, "deny");

    // 3. Same-origin localhost popup from an authorized localhost:5173 agent tab continues to work.
    const localOwner = makeFakeWebContents(430, "http://localhost:5173/app");
    const localLifecycle = createPreviewPopupLifecycle(localOwner as never, () => undefined, {
      openerTabId: "tab-local-agent",
      isAgentOrBackground: () => true,
      isAgent: () => true,
      getAllowedLoopbackOrigin: () => "http://localhost:5173",
    });
    const localPopupAllowed = localLifecycle.open({
      url: "http://localhost:5173/oauth",
      disposition: "new-window",
      features: "width=400,height=400",
    } as never);
    assert.equal(localPopupAllowed.action, "allow");
    const crossPortDenied = localLifecycle.open({
      url: "http://127.0.0.1:3873/admin",
      disposition: "new-window",
      features: "width=400,height=400",
    } as never);
    assert.equal(crossPortDenied.action, "deny");

    assert.ok(blocked.length >= 6);
    localLifecycle.dispose();
    lifecycle.dispose();
  });
});
