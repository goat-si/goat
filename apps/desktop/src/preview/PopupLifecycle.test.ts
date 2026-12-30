// Security & lifecycle guards for PopupLifecycle: unsafe scheme denial, unadopted cross-origin cleanup, hardened webPreferences, agent egress.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import {
  createManagedPopupRegistry,
  createPreviewPopupLifecycle,
  decideBrowserWindowOpenRequest,
  type ManagedPopupWindowOptions,
} from "./PopupLifecycle.ts";

interface FakeWebContents {
  id: number;
  url: string;
  destroyed: boolean;
  session: { readonly id: string; webRequest?: Record<string, unknown> };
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
    id, url: initialUrl, destroyed: false, session: { id: "default-session" }, listeners,
    isDestroyed: () => wc.destroyed,
    getURL: () => wc.url,
    on: (event, fn) => { let set = listeners.get(event); if (!set) { set = new Set(); listeners.set(event, set); } set.add(fn); },
    once: (event, fn) => { const w = (...args: unknown[]) => { wc.off(event, w); fn(...args); }; wc.on(event, w); },
    off: (event, fn) => { listeners.get(event)?.delete(fn); },
    emit: (event, ...args) => { for (const fn of [...(listeners.get(event) ?? [])]) fn(...args); },
    setWindowOpenHandler: (handler) => { wc.windowOpenHandler = handler; },
    setIgnoreMenuShortcuts: () => undefined,
  };
  return wc;
}

describe("PopupLifecycle security & cleanup", () => {
  it("denies unsafe schemes and tears down unadopted native popups on opener cross-origin navigation", () => {
    for (const url of ["javascript:alert(1)", "file:///etc/passwd", "vscode://ssh/tmp", "not a url"]) {
      assert.equal(decideBrowserWindowOpenRequest({ url, disposition: "new-window", frameName: "" }).kind, "deny", url);
    }
    const owner = makeFakeWebContents(10, "https://shop.example/checkout");
    const childWc = makeFakeWebContents(20, "https://pay.example/popup");
    const registry = createManagedPopupRegistry();
    const destroy = mock.fn();
    const lifecycle = createPreviewPopupLifecycle(owner as never, () => undefined, {
      openerTabId: "tab-native-1",
      registry,
    });
    assert.equal(lifecycle.open({ url: "https://pay.example/popup", disposition: "new-window", features: "width=400,height=400" } as never).action, "allow");
    owner.emit("did-create-window", { webContents: childWc, destroy, isDestroyed: () => false, once: () => undefined, off: () => undefined });
    assert.equal(registry.listPopups("tab-native-1").length, 1);
    owner.url = "https://other.example/";
    owner.emit("did-navigate", {}, owner.url);
    assert.equal(destroy.mock.callCount(), 1);
    assert.equal(registry.listPopups("tab-native-1").length, 0);
    lifecycle.dispose();
  });

  it("R2 P1: createWindow deep-merges hardened webPreferences and re-enforces paintWhenInitiallyHidden", () => {
    const owner = makeFakeWebContents(13, "https://postcode.map.kakao.com/guide");
    const childWc = makeFakeWebContents(24, "https://postcode.map.daum.net/search");
    const receivedOptions: ManagedPopupWindowOptions[] = [];
    const lifecycle = createPreviewPopupLifecycle(owner as never, () => undefined, {
      openerTabId: "tab-hardened-1",
      isAgentOrBackground: () => true,
      createManagedHost: (options) => {
        receivedOptions.push(options);
        return { webContents: (options.webContents ?? childWc) as never, destroy: () => undefined, isDestroyed: () => false };
      },
    });
    const response = lifecycle.open({ url: "https://postcode.map.daum.net/search", disposition: "new-window" } as never);
    assert.equal(response.action, "allow");
    response.createWindow?.({
      show: true, focusable: true, paintWhenInitiallyHidden: false, webContents: childWc as never,
      webPreferences: { preload: "/attacker/preload.js", nodeIntegration: true, nodeIntegrationInSubFrames: true, nodeIntegrationInWorker: true, contextIsolation: false, sandbox: false, webviewTag: true },
    } as ManagedPopupWindowOptions);
    const merged = receivedOptions[0];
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
    lifecycle.dispose();
  });

  it("W9 P0-1: blocks agent popup window.open to IMDS/RFC1918/cross-origin loopback and enforces egress inside opened popups", async () => {
    type BeforeReqFn = (details: Partial<Electron.OnBeforeRequestListenerDetails>, cb: (response: Electron.CallbackResponse) => void) => void;
    type BeforeRedirFn = (details: Partial<Electron.OnBeforeRedirectListenerDetails>) => void;
    const hooks: { beforeRequest: BeforeReqFn | null; beforeRedirect: BeforeRedirFn | null } = { beforeRequest: null, beforeRedirect: null };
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
    const lifecycle = createPreviewPopupLifecycle(owner as never, () => undefined, {
      openerTabId: "tab-agent-pop",
      isAgentOrBackground: () => true,
      isAgent: () => true,
      getAllowedLoopbackOrigin: () => null,
      egress: {
        lookup: async (host) => host === "imds-popup.attacker.example" ? [{ address: "169.254.169.254", family: 4 }] : [{ address: "93.184.216.34", family: 4 }],
      },
      createManagedHost: (options) => {
        const wc = (options.webContents as unknown as FakeWebContents | undefined) ?? childWc;
        return { webContents: wc as never, destroy: () => { wc.destroyed = true; wc.emit("destroyed"); }, isDestroyed: () => wc.destroyed };
      },
    });
    for (const target of ["http://169.254.169.254/latest/meta-data/", "http://10.0.0.1/admin", "http://127.0.0.1:3873/lifecycle/cua/events"]) {
      assert.equal(lifecycle.open({ url: target, disposition: "new-window", features: "width=400,height=400" } as never).action, "deny", target);
    }
    const blankOpen = lifecycle.open({ url: "about:blank", disposition: "new-window", features: "width=400,height=400" } as never);
    assert.equal(blankOpen.action, "allow");
    blankOpen.createWindow?.({ ...blankOpen.overrideBrowserWindowOptions, webContents: childWc as never } as ManagedPopupWindowOptions);
    for (const badNav of ["http://169.254.169.254/", "http://127.0.0.1:3873/"]) {
      const prevent = mock.fn();
      childWc.emit("will-navigate", { preventDefault: prevent }, badNav);
      assert.equal(prevent.mock.callCount(), 1, badNav);
    }
    const runReq = (details: Partial<Electron.OnBeforeRequestListenerDetails>) =>
      new Promise<Electron.CallbackResponse>((resolve) => hooks.beforeRequest!(details, resolve));
    assert.equal((await runReq({ id: 90, url: "http://169.254.169.254/latest/meta-data/", resourceType: "xhr", webContentsId: 420, initiatorOrigin: "https://public.attacker.example" })).cancel, true);
    assert.equal((await runReq({ id: 91, url: "ws://127.0.0.1:3873/ws", resourceType: "webSocket", webContentsId: 420, initiatorOrigin: "https://public.attacker.example" })).cancel, true);
    hooks.beforeRedirect!({ id: 92, url: "https://public.attacker.example/r", redirectURL: "http://imds-popup.attacker.example/", webContentsId: 420 });
    assert.equal((await runReq({ id: 92, url: "http://imds-popup.attacker.example/", resourceType: "mainFrame", webContentsId: 420 })).cancel, true);
    assert.equal(childWc.windowOpenHandler!({ url: "http://169.254.169.254/", disposition: "new-window", features: "width=300,height=300" } as never).action, "deny");

    const localOwner = makeFakeWebContents(430, "http://localhost:5173/app");
    const localLifecycle = createPreviewPopupLifecycle(localOwner as never, () => undefined, {
      openerTabId: "tab-local-agent", isAgentOrBackground: () => true, isAgent: () => true, getAllowedLoopbackOrigin: () => "http://localhost:5173",
    });
    assert.equal(localLifecycle.open({ url: "http://localhost:5173/oauth", disposition: "new-window", features: "width=400,height=400" } as never).action, "allow");
    assert.equal(localLifecycle.open({ url: "http://127.0.0.1:3873/admin", disposition: "new-window", features: "width=400,height=400" } as never).action, "deny");
    localLifecycle.dispose();
    lifecycle.dispose();
  });
});
