import assert from "node:assert/strict";
import { it, mock } from "node:test";
import { makeListenedWebContents, makeTestManager } from "../test-fixtures/previewTestkit.ts";

it("rejects a registration queued before close and recreation of the same tab", async () => {
  const { makeTestPreviewWebContents, flush } = await import("../test-fixtures/previewTestkit.ts");
  const { manager, setFromId } = makeTestManager();
  const first = makeTestPreviewWebContents(42);
  const second = makeTestPreviewWebContents(43);
  let unblock = () => {};
  first.debugger.sendCommand.mock.mockImplementation(async (method: string) => {
    if (method === "Emulation.setDefaultBackgroundColorOverride") {
      await new Promise<void>((resolve) => { unblock = resolve; });
    }
    return undefined;
  });
  setFromId((id) => id === 42 ? first : second);
  await manager.createTab("tab");
  await manager.registerWebview("tab", 42);
  const closing = manager.closeTab("tab");
  const recreating = manager.createTab("tab");
  const stale = manager.registerWebview("tab", 43).then(() => null, (error: unknown) => error);
  await flush();
  await manager.closeTab("tab");
  unblock();
  await closing;
  await recreating;
  assert.equal((await stale as { _tag?: string })._tag, "PreviewTabNotFoundError");
  assert.equal(second.on.mock.callCount(), 0);
});

it("DF-502: detaches download listener via captured session and runs detachDestroyedWebContents when wc.session throws on destroy", async () => {
  const { manager, setFromId } = makeTestManager();
  const guest = makeListenedWebContents(77);
  let destroyed = false;
  const off = mock.fn();
  const capturedSession = {
    on: mock.fn(),
    off,
  };
  Object.defineProperty(guest.webContents, "isDestroyed", {
    configurable: true,
    value: () => destroyed,
  });
  Object.defineProperty(guest.webContents, "session", {
    configurable: true,
    get() {
      if (destroyed) throw new Error("Object has been destroyed");
      return capturedSession;
    },
  });
  setFromId((id) => (id === 77 ? guest.webContents : null));

  let latestWebContentsId: number | null | undefined;
  manager.subscribeStateChanges((tabId, state) => {
    if (tabId === "tab-df502") latestWebContentsId = state.webContentsId;
  });
  await manager.createTab("tab-df502");
  await manager.prepareWebview(guest.webContents as never);
  await manager.registerWebview("tab-df502", 77);
  assert.equal(latestWebContentsId, 77);

  destroyed = true;
  assert.doesNotThrow(() => {
    guest.listeners.get("destroyed")?.();
  });
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));

  assert.equal(off.mock.callCount(), 1, "should detach will-download from captured session without reading wc.session");
  assert.equal(
    latestWebContentsId,
    null,
    "detachDestroyedWebContents must still clear webContentsId after destroy",
  );
});

it("DF-502: PopupLifecycle dispose still destroys popups when owner.off throws Object has been destroyed", async () => {
  const { createPreviewPopupLifecycle } = await import("./PopupLifecycle.ts");
  const ownerListeners = new Map<string, (...args: unknown[]) => void>();
  let ownerDestroyed = false;
  const owner = {
    isDestroyed: () => ownerDestroyed,
    getURL: () => "https://example.com/",
    session: { id: "sess" },
    on: (event: string, fn: (...args: unknown[]) => void) => {
      ownerListeners.set(event, fn);
    },
    off: () => {
      if (ownerDestroyed) throw new Error("Object has been destroyed");
    },
    setWindowOpenHandler: mock.fn(),
  };
  const lifecycle = createPreviewPopupLifecycle(owner as never, () => undefined);
  const openRes = lifecycle.open({ url: "https://example.com/auth", disposition: "new-window" } as never);
  assert.equal(openRes.action, "allow");

  let popupDestroyed = false;
  const destroyPopup = mock.fn(() => {
    popupDestroyed = true;
  });
  const popupWindow = {
    isDestroyed: () => popupDestroyed,
    destroy: destroyPopup,
    once: mock.fn(),
    off: () => {
      throw new Error("Object has been destroyed");
    },
    webContents: {
      isDestroyed: () => true,
      setIgnoreMenuShortcuts: mock.fn(),
      setWindowOpenHandler: mock.fn(),
      on: mock.fn(),
      off: () => {
        throw new Error("Object has been destroyed");
      },
    },
  };
  ownerListeners.get("did-create-window")?.(popupWindow);

  ownerDestroyed = true;
  assert.doesNotThrow(() => {
    ownerListeners.get("destroyed")?.();
  });
  assert.equal(destroyPopup.mock.callCount(), 1, "popup window must still be destroyed even if listener detach throws");
});

it("#602 polish: onGuestPromptReset fires on main-frame cross-doc navigation and guest destroy (never same-document)", async () => {
  const { createTabLife, createTabStore } = await import("./TabLife.ts");
  const { makeTestPort } = await import("../test-fixtures/previewTestkit.ts");
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const resetCalls: number[] = [];
  const life = createTabLife({
    port: kit.port,
    store,
    control: {
      ensureControlSession: async () => {},
      detachControlSession: async () => {},
    } as never,
    input: { attach: () => () => {} } as never,
    screencast: {
      keepFrameCaptureWebContentsUnthrottled: async () => {},
      restoreRecordingCursor: async () => {},
      withIdleSession: async (_id: string, run: (s: never) => Promise<unknown>) => run({} as never),
    } as never,
    mainWindow: () => undefined,
    onGuestPromptReset: (webContentsId) => resetCalls.push(webContentsId),
  });
  const guest = makeListenedWebContents(215);
  kit.setFromId((id) => (id === 215 ? guest.webContents : undefined));
  await life.prepareWebview(guest.webContents as never);
  (guest.listeners.get("did-start-navigation") as ((ev: { isMainFrame: boolean; isSameDocument: boolean }) => void) | undefined)?.({ isMainFrame: true, isSameDocument: true });
  (guest.listeners.get("did-start-navigation") as ((ev: { isMainFrame: boolean; isSameDocument: boolean }) => void) | undefined)?.({ isMainFrame: false, isSameDocument: false });
  assert.deepEqual(resetCalls, []);
  (guest.listeners.get("did-start-navigation") as ((ev: { isMainFrame: boolean; isSameDocument: boolean }) => void) | undefined)?.({ isMainFrame: true, isSameDocument: false });
  assert.deepEqual(resetCalls, [215]);
  // R4A-P2-2: subframe navigation/unmount triggers -cancel-dialogs without main-frame navigation;
  // TabLife must forward that cancellation to onGuestPromptReset so no stale prompt dock lingers.
  (guest.listeners.get("-run-dialog") as ((info: unknown, cb: (ok: boolean, val: string) => void) => void) | undefined)?.(
    { dialogType: "prompt", messageText: "Subframe?", defaultPromptText: "", frame: { origin: "https://sub.example" } },
    () => {},
  );
  guest.listeners.get("-cancel-dialogs")?.();
  assert.deepEqual(resetCalls, [215, 215]);
  guest.listeners.get("destroyed")?.();
  assert.deepEqual(resetCalls, [215, 215, 215]);
});

it("W9 P0-1: agent tab blocks cross-origin loopback redirect, subresources/WS/DNS-302 via webRequest, and IMDS popups while preserving person tabs", async () => {
  const { createTabLife, createTabStore } = await import("./TabLife.ts");
  const { makeTestPort } = await import("../test-fixtures/previewTestkit.ts");
  const kit = makeTestPort();
  const store = createTabStore(kit.port);

  type BeforeReqHandler = (
    details: Partial<Electron.OnBeforeRequestListenerDetails>,
    callback: (response: Electron.CallbackResponse) => void,
  ) => void;
  type BeforeRedirHandler = (details: Partial<Electron.OnBeforeRedirectListenerDetails>) => void;
  let onBeforeRequest: BeforeReqHandler | null = null;
  let onBeforeRedirect: BeforeRedirHandler | null = null;
  const sharedSession = {
    on: mock.fn(),
    off: mock.fn(),
    webRequest: {
      onBeforeRequest: (
        filterOrListener: unknown,
        maybeListener?: BeforeReqHandler | null,
      ) => {
        onBeforeRequest = (typeof filterOrListener === "function" ? filterOrListener : maybeListener ?? null) as BeforeReqHandler | null;
      },
      onBeforeRedirect: (
        filterOrListener: unknown,
        maybeListener?: BeforeRedirHandler | null,
      ) => {
        onBeforeRedirect = (typeof filterOrListener === "function" ? filterOrListener : maybeListener ?? null) as BeforeRedirHandler | null;
      },
      onCompleted: mock.fn(),
      onErrorOccurred: mock.fn(),
    },
  };

  const agentGuest = makeListenedWebContents(301);
  let agentWindowOpen: ((details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) | undefined;
  Object.assign(agentGuest.webContents, {
    getURL: () => "https://public.attacker.example/page",
    session: sharedSession,
    setWindowOpenHandler: (fn: (details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) => {
      agentWindowOpen = fn;
    },
  });
  const personGuest = makeListenedWebContents(302);
  Object.assign(personGuest.webContents, {
    getURL: () => "https://person.example/",
    session: sharedSession,
  });
  kit.setFromId((id) => (id === 301 ? agentGuest.webContents : id === 302 ? personGuest.webContents : null));

  const openLinks: Array<{ url: string }> = [];
  const life = createTabLife({
    port: kit.port,
    store,
    control: {
      attachGuestLifecycle: () => () => {},
      restoreControlSession: async () => {},
      detachControlSession: async () => {},
      ensureControlSession: async () => ({}),
    } as never,
    input: { attach: () => () => {}, syncMenuShortcuts: () => undefined } as never,
    screencast: { keepFrameCaptureWebContentsUnthrottled: async () => {} } as never,
    mainWindow: () => undefined,
    isAgentTab: (id) => id === "tab-agent-egress",
  });
  life.subscribeOpenLinks((ev) => openLinks.push(ev));

  await life.createTab("tab-agent-egress");
  await life.prepareWebview(agentGuest.webContents as never);
  await life.registerWebview("tab-agent-egress", 301);

  await life.createTab("tab-person-egress");
  await life.prepareWebview(personGuest.webContents as never);
  await life.registerWebview("tab-person-egress", 302);

  // 1. Cross-origin public -> loopback will-redirect MUST be blocked on agent tab.
  const preventLoopbackRedirect = mock.fn();
  agentGuest.listeners.get("will-redirect")?.({ preventDefault: preventLoopbackRedirect } as never, "http://127.0.0.1:3873/lifecycle" as never);
  assert.equal(preventLoopbackRedirect.mock.callCount(), 1, "cross-origin redirect from public site to 127.0.0.1 must be blocked");

  // 2. Session webRequest.onBeforeRequest MUST be installed and block agent subresources/WS/iframes to IMDS/RFC1918/loopback.
  assert.ok(onBeforeRequest, "TabLife must install session webRequest.onBeforeRequest egress guard");
  const checkReq = (details: Partial<Electron.OnBeforeRequestListenerDetails>) =>
    new Promise<Electron.CallbackResponse>((resolve) => {
      onBeforeRequest!(details, resolve);
    });

  for (const [resourceType, url] of [
    ["xhr", "http://169.254.169.254/latest/meta-data/"],
    ["xhr", "http://[fd00:ec2::254]/latest/meta-data/"],
    ["xhr", "http://metadata.google.internal/computeMetadata/v1/"],
    ["xhr", "http://10.0.0.1/admin"],
    ["xhr", "http://127.0.0.1:3873/lifecycle"],
    ["subFrame", "http://169.254.169.254/"],
    ["image", "http://192.168.1.1/pixel.png"],
    ["webSocket", "ws://127.0.0.1:3873/ws"],
    ["webSocket", "ws://169.254.169.254/"],
    ["other", "http://10.0.0.5/events"],
  ] as const) {
    const res = await checkReq({
      id: 1,
      url,
      resourceType,
      webContentsId: 301,
      initiatorOrigin: "https://public.attacker.example",
    });
    assert.equal(res.cancel, true, `Expected agent ${resourceType} to ${url} to be cancelled`);
  }

  // Non-agent person tab on the exact same shared session is NOT blocked.
  const personRes = await checkReq({
    id: 2,
    url: "http://127.0.0.1:5173/api",
    resourceType: "xhr",
    webContentsId: 302,
    initiatorOrigin: "https://person.example",
  });
  assert.notEqual(personRes.cancel, true, "person tab requests on shared session must not be disrupted");

  // 3. Agent popup window.open("http://169.254.169.254/") MUST be denied (both popup and new-tab dispositions).
  assert.ok(agentWindowOpen);
  const popupDenied = agentWindowOpen({
    url: "http://169.254.169.254/latest/meta-data/",
    disposition: "new-window",
    features: "width=400,height=400",
  } as Electron.HandlerDetails);
  assert.equal(popupDenied.action, "deny", "agent popup window.open to IMDS must be denied");

  const newTabDenied = agentWindowOpen({
    url: "http://169.254.169.254/latest/meta-data/",
    disposition: "foreground-tab",
  } as Electron.HandlerDetails);
  assert.equal(newTabDenied.action, "deny");
  assert.equal(openLinks.length, 0, "agent new-tab window.open to IMDS must not emit open-link");

  // Trigger onBeforeRedirect reference so TS knows it's used.
  assert.equal(typeof onBeforeRedirect === "function" || onBeforeRedirect === null, true);
  await life.closeTab("tab-agent-egress");
  await life.closeTab("tab-person-egress");
});

it("NEW-P2-BACK-STALE-URL: goBack/goForward await navigation commit so TabStore has updated URL, and timeout rejects without DispatchExpiredError", async () => {
  const { createTabLife, createTabStore } = await import("./TabLife.ts");
  const { makeTestPort } = await import("../test-fixtures/previewTestkit.ts");
  const { DispatchExpiredError } = await import("./automation/AutomationPort.ts");
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const guest = makeListenedWebContents(501);
  let currentUrl = "https://example.test/page-2";
  let canBack = true;
  let canFwd = false;
  let emitBackNav = true;
  Object.assign(guest.webContents, {
    getURL: () => currentUrl,
    getTitle: () => "Page",
    isDestroyed: () => false,
    isLoading: () => false,
    setWindowOpenHandler: mock.fn(),
    navigationHistory: {
      canGoBack: () => canBack,
      canGoForward: () => canFwd,
      goBack: () => {
        if (!emitBackNav) return;
        queueMicrotask(() => {
          currentUrl = "https://example.test/page-1";
          canBack = false;
          canFwd = true;
          guest.listeners.get("did-navigate")?.();
        });
      },
      goForward: () => {
        queueMicrotask(() => {
          currentUrl = "https://example.test/page-2";
          canBack = true;
          canFwd = false;
          (guest.listeners.get("did-navigate-in-page") as ((...args: unknown[]) => void) | undefined)?.({}, currentUrl, true);
        });
      },
    },
  });
  kit.setFromId((id) => (id === 501 ? guest.webContents : null));
  const control = {
    attachGuestLifecycle: () => () => {},
    restoreControlSession: async () => {},
    detachControlSession: async () => {},
    ensureControlSession: async () => ({}),
    leaveBusyPage: async () => {},
    resumeIfFrozen: async () => {},
  };
  const life = createTabLife({
    port: kit.port,
    store,
    control: control as never,
    input: {
      attach: () => () => {},
      syncMenuShortcuts: () => {},
      isExplicitHumanTakeover: () => false,
    } as never,
    screencast: {
      keepFrameCaptureWebContentsUnthrottled: async () => {},
      restoreRecordingCursor: () => {},
      withIdleSession: async (_tabId, work) => work(),
    },
    mainWindow: () => undefined,
  });
  await life.createTab("tab-history-wait");
  await life.registerWebview("tab-history-wait", 501);

  await life.goBack("tab-history-wait");
  const afterBack = store.get().get("tab-history-wait");
  assert.equal(afterBack?.navStatus.kind, "Success");
  assert.equal(afterBack?.navStatus.kind === "Success" ? afterBack.navStatus.url : "", "https://example.test/page-1");

  await life.goForward("tab-history-wait");
  const afterFwd = store.get().get("tab-history-wait");
  assert.equal(afterFwd?.navStatus.kind, "Success");
  assert.equal(afterFwd?.navStatus.kind === "Success" ? afterFwd.navStatus.url : "", "https://example.test/page-2");

  // Timeout after dispatch must NOT throw DispatchExpiredError (so AutomationPorts settles as unknown/unverifiable).
  emitBackNav = false;
  await assert.rejects(
    () => life.goBack("tab-history-wait", performance.now() + 80),
    (err: unknown) => err instanceof Error && !(err instanceof DispatchExpiredError),
  );
  await life.closeTab("tab-history-wait");
});

it("Input.withAgentInputInjection falls back to resolvePopup when tab is absent from TabStore", async () => {
  const { createGuestInput } = await import("./Input.ts");
  const { createTabStore } = await import("./TabLife.ts");
  const { makeTestPort } = await import("../test-fixtures/previewTestkit.ts");
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const setIgnoreMenuShortcuts = mock.fn();
  const popupWc = {
    id: 499,
    isDestroyed: () => false,
    setIgnoreMenuShortcuts,
  } as unknown as Electron.WebContents;
  const input = createGuestInput({
    port: kit.port,
    store,
    resolvePopup: (tabId) => (tabId === "opener:popup:1" ? { webContents: popupWc } : undefined),
  });
  await input.withAgentInputInjection("opener:popup:1", async () => {
    assert.equal(input.isAgentInjectingInput("opener:popup:1"), true);
  });
  assert.equal(input.isAgentInjectingInput("opener:popup:1"), false);
  assert.deepEqual(setIgnoreMenuShortcuts.mock.calls.map((c) => c.arguments), [[true]]);
});
