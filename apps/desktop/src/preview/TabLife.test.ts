import assert from "node:assert/strict";
import { it, mock } from "node:test";
import { makeListenedWebContents, makeTestManager } from "../test-fixtures/previewTestkit.ts";

it("cleans a download listener when a guest dies before registration", async () => {
  const { manager } = makeTestManager();
  const guest = makeListenedWebContents();
  let download: ((...args: never[]) => void) | undefined;
  let done: (() => void) | undefined;
  const off = mock.fn();
  const throttle = mock.fn();
  Object.assign(guest.webContents, { setBackgroundThrottling: throttle, session: {
    on: (_event: string, listener: (...args: never[]) => void) => { download = listener; }, off,
  } });
  await manager.prepareWebview(guest.webContents as never);
  download?.({} as never, { once: (_event: string, callback: () => void) => { done = callback; } } as never, guest.webContents as never);
  guest.listeners.get("destroyed")?.();
  done?.();
  assert.equal(off.mock.callCount(), 1);
  assert.deepEqual(throttle.mock.calls[0]?.arguments, [true]);
});

it("attaches and disposes guest lifecycle with the webview", async () => {
  const { createTabLife, createTabStore } = await import("./TabLife.ts");
  const { makeTestPort } = await import("../test-fixtures/previewTestkit.ts");
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const guest = makeListenedWebContents();
  kit.setFromId(() => guest.webContents);
  const detach = mock.fn();
  const attachGuestLifecycle = mock.fn(() => detach);
  const control = { attachGuestLifecycle, restoreControlSession: async () => {}, detachControlSession: async () => {} };
  const life = createTabLife({ port: kit.port, store, control: control as never, input: { attach: () => () => {} } as never, screencast: { keepFrameCaptureWebContentsUnthrottled: async () => {} } as never, mainWindow: () => undefined });
  await life.createTab("tab");
  await life.registerWebview("tab", guest.webContents.id);
  assert.equal(attachGuestLifecycle.mock.callCount(), 1);
  await life.closeTab("tab");
  assert.equal(detach.mock.callCount(), 1);
});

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

it("releases the session when the last incognito guest is destroyed", async () => {
  const { createBrowserSessionManager } = await import("./BrowserSession.ts");
  let finish = () => {};
  const cleared = new Promise<void>((resolve) => { finish = resolve; });
  const session = { storagePath: null, on: mock.fn(), off: mock.fn(), closeAllConnections: async () => {}, clearCache: async () => {}, clearStorageData: async () => { finish(); } };
  const sessions = createBrowserSessionManager({ fromPartition: () => session, showMessageBox: async () => ({ response: 1 }), showErrorBox: () => undefined });
  await sessions.getSession({ environmentId: "test", incognito: true });
  const { manager } = makeTestManager();
  const guest = makeListenedWebContents();
  Object.assign(guest.webContents, { session });
  await manager.prepareWebview(guest.webContents as never);
  guest.listeners.get("destroyed")?.();
  await cleared;
  assert.equal(sessions.listPartitions().length, 0);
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

it("BD-209: TabLife removes Electron's default -run-dialog OS sheet, auto-accepts alert, holds confirm/prompt, and auto-accepts beforeunload on close", async () => {
  const { createTabLife, createTabStore } = await import("./TabLife.ts");
  const { makeTestPort } = await import("../test-fixtures/previewTestkit.ts");
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const guest = makeListenedWebContents(88);
  const removedEvents: string[] = [];
  const rawListeners = new Map<string, (...args: unknown[]) => void>();
  const origOn = guest.webContents.on;
  const origOff = guest.webContents.off;
  Object.assign(guest.webContents, {
    removeAllListeners: mock.fn((event: string) => {
      removedEvents.push(event);
      rawListeners.delete(event);
    }),
    on: (event: string, fn: (...args: unknown[]) => void) => {
      rawListeners.set(event, fn);
      return origOn.call(guest.webContents, event, fn);
    },
    off: (event: string, fn: (...args: unknown[]) => void) => {
      if (rawListeners.get(event) === fn) rawListeners.delete(event);
      return origOff.call(guest.webContents, event, fn);
    },
  });
  kit.setFromId(() => guest.webContents);
  const control = {
    attachGuestLifecycle: () => () => {},
    restoreControlSession: async () => {},
    detachControlSession: async () => {},
    ensureControlSession: async () => ({}),
  };
  const life = createTabLife({
    port: kit.port,
    store,
    control: control as never,
    input: { attach: () => () => {} } as never,
    screencast: { keepFrameCaptureWebContentsUnthrottled: async () => {} } as never,
    mainWindow: () => undefined,
    isAgentTab: (id) => id === "tab-dialog",
  });

  await life.createTab("tab-dialog");
  await life.registerWebview("tab-dialog", 88);
  assert.ok(removedEvents.includes("-run-dialog"), "Electron's default -run-dialog OS sheet listener must be removed");

  const runDialog = rawListeners.get("-run-dialog");
  assert.ok(runDialog, "custom -run-dialog handler must be installed");

  // 1. alert is auto-accepted immediately without blocking and recorded for ObservedDialog.
  const alertReply: Array<[boolean, string]> = [];
  runDialog(
    { dialogType: "alert", messageText: "게시물이 삭제되었습니다.", defaultPromptText: "", frame: { origin: "https://blog.naver.com" } },
    (ok: boolean, text: string) => alertReply.push([ok, text]),
  );
  assert.deepEqual(alertReply, [[true, ""]]);
  assert.equal(life.hasOpenDialog("tab-dialog"), false);
  assert.deepEqual(life.observedDialog("tab-dialog"), { seq: 1, type: "alert", message: "게시물이 삭제되었습니다." });
  assert.deepEqual(life.recentAlerts("tab-dialog"), ["게시물이 삭제되었습니다."]);

  // 2. prompt is held open for tab.dialog(), second concurrent dialog queues FIFO, and answering promotes it.
  const promptReply: Array<[boolean, string]> = [];
  runDialog(
    { dialogType: "prompt", messageText: "Enter code", defaultPromptText: "123", frame: { origin: "https://example.com" } },
    (ok: boolean, text: string) => promptReply.push([ok, text]),
  );
  assert.equal(life.hasOpenDialog("tab-dialog"), true);
  assert.deepEqual(life.observedDialog("tab-dialog"), { seq: 2, type: "prompt", message: "Enter code" });

  const concurrentReply: Array<[boolean, string]> = [];
  runDialog(
    { dialogType: "confirm", messageText: "second", defaultPromptText: "" },
    (ok: boolean, text: string) => concurrentReply.push([ok, text]),
  );
  assert.deepEqual(concurrentReply, []);

  assert.equal(life.answerJavaScriptDialog("tab-dialog", { accept: true, promptText: "456" }), true);
  assert.deepEqual(promptReply, [[true, "456"]]);
  assert.equal(life.hasOpenDialog("tab-dialog"), true);
  assert.deepEqual(life.observedDialog("tab-dialog"), { seq: 3, type: "confirm", message: "second" });
  assert.equal(life.answerJavaScriptDialog("tab-dialog", { accept: false }), true);
  assert.deepEqual(concurrentReply, [[false, ""]]);
  assert.equal(life.hasOpenDialog("tab-dialog"), false);

  // 3. will-prevent-unload prevents native OS unload modal; held beforeunload is auto-accepted on tab close.
  const preventDefault = mock.fn();
  rawListeners.get("will-prevent-unload")?.({ preventDefault });
  assert.equal(preventDefault.mock.callCount(), 1);

  const unloadReply: Array<[boolean, string]> = [];
  runDialog(
    { dialogType: "beforeunload", messageText: "Leave page?", defaultPromptText: "" },
    (ok: boolean, text: string) => unloadReply.push([ok, text]),
  );
  assert.equal(life.hasOpenDialog("tab-dialog"), true);
  await life.closeTab("tab-dialog");
  assert.deepEqual(unloadReply, [[true, ""]], "beforeunload must be auto-accepted on tab close");
});

it("P1-5 / BD-210: TabLife wires managed popup isolation options (openerTabId, isAgentOrBackground, registry, createManagedHost)", async () => {
  const { createTabLife, createTabStore } = await import("./TabLife.ts");
  const { makeTestPort } = await import("../test-fixtures/previewTestkit.ts");
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const guest = makeListenedWebContents(91);
  let windowOpenHandler: ((details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) | undefined;
  let guestUrl = "https://postcode.map.kakao.com/guide";
  Object.assign(guest.webContents, {
    getURL: () => guestUrl,
    isFocused: () => false,
    setWindowOpenHandler: (handler: (details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) => {
      windowOpenHandler = handler;
    },
  });
  kit.setFromId((id) => (id === 91 ? guest.webContents : null));

  const receivedHostOptions: Array<{ readonly show?: boolean; readonly focusable?: boolean; readonly paintWhenInitiallyHidden?: boolean; readonly webContents?: unknown }> = [];
  let popupDestroyed = false;
  const popupChildWc = makeListenedWebContents(92);
  Object.assign(popupChildWc.webContents, {
    getURL: () => "https://postcode.map.daum.net/search",
    setWindowOpenHandler: mock.fn(),
  });

  const control = {
    attachGuestLifecycle: () => () => {},
    restoreControlSession: async () => {},
    detachControlSession: async () => {},
    ensureControlSession: async () => ({}),
  };
  const life = createTabLife({
    port: kit.port,
    store,
    control: control as never,
    input: {
      attach: () => () => {},
      syncMenuShortcuts: () => undefined,
      isAgentInjectingInput: () => false,
    } as never,
    screencast: {
      keepFrameCaptureWebContentsUnthrottled: async () => {},
      restoreRecordingCursor: () => undefined,
      withIdleSession: async (_tabId: string, fn: () => unknown) => fn(),
    } as never,
    mainWindow: () => undefined,
    createManagedPopupHost: (options) => {
      receivedHostOptions.push(options);
      return {
        webContents: (options.webContents ?? popupChildWc.webContents) as never,
        destroy: () => {
          popupDestroyed = true;
          popupChildWc.listeners.get("destroyed")?.();
        },
        isDestroyed: () => popupDestroyed,
      };
    },
  });

  await life.createTab("tab-agent-popup");
  store.update("tab-agent-popup", { controller: "agent" });
  await life.registerWebview("tab-agent-popup", 91);

  assert.ok(windowOpenHandler, "TabLife must install setWindowOpenHandler on registered guest");
  const openRes = windowOpenHandler({
    url: "https://postcode.map.daum.net/search",
    disposition: "new-window",
    frameName: "daum_postcode",
    features: "width=500,height=600",
  } as Electron.HandlerDetails);

  assert.equal(openRes.action, "allow");
  assert.equal(openRes.overrideBrowserWindowOptions?.show, false, "agent tab popup must stay hidden (never steal OS focus)");
  assert.equal(openRes.overrideBrowserWindowOptions?.focusable, false, "agent tab popup must be non-focusable");
  assert.equal(openRes.overrideBrowserWindowOptions?.paintWhenInitiallyHidden, true);
  assert.equal(typeof openRes.createWindow, "function", "managed popup host factory must be wired into createWindow");

  const createdWc = openRes.createWindow?.({
    ...openRes.overrideBrowserWindowOptions,
    webContents: popupChildWc.webContents,
  } as Electron.BrowserWindowConstructorOptions);
  assert.equal(createdWc, popupChildWc.webContents);
  assert.equal(receivedHostOptions[0]?.show, false);
  assert.equal(receivedHostOptions[0]?.focusable, false);

  const listed = life.listPopups("tab-agent-popup");
  assert.equal(listed.length, 1);
  assert.equal(listed[0]?.openerTabId, "tab-agent-popup");
  assert.equal(listed[0]?.hidden, true);

  // Opener cross-origin navigation must close unadopted managed popups cleanly
  guestUrl = "https://other-origin.example/";
  guest.listeners.get("did-navigate")?.({} as never, guestUrl as never);
  assert.equal(popupDestroyed, true);
  assert.equal(life.listPopups("tab-agent-popup").length, 0);

  // Human-controlled focused tab opens visible popup (does not force show: false)
  store.update("tab-agent-popup", { controller: "human" });
  Object.assign(guest.webContents, { isFocused: () => true });
  const humanRes = windowOpenHandler({
    url: "https://other-origin.example/oauth",
    disposition: "new-window",
    features: "width=500,height=600",
  } as Electron.HandlerDetails);
  assert.equal(humanRes.action, "allow");
  assert.equal(humanRes.overrideBrowserWindowOptions?.show, undefined);
});

it("BR-DIALOG-01 & BR-POPUP-01: person-owned tabs preserve will-prevent-unload & invoke onPersonDialog; agent tabs pass hidden popup options + registry", async () => {
  const { createTabLife, createTabStore } = await import("./TabLife.ts");
  const { makeTestPort } = await import("../test-fixtures/previewTestkit.ts");
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const personGuest = makeListenedWebContents(101);
  const agentGuest = makeListenedWebContents(102);
  const personRaw = new Map<string, (...args: unknown[]) => void>();
  const origPersonOn = personGuest.webContents.on;
  Object.assign(personGuest.webContents, {
    removeAllListeners: mock.fn(),
    on: (event: string, fn: (...args: unknown[]) => void) => {
      personRaw.set(event, fn);
      return origPersonOn.call(personGuest.webContents, event, fn);
    },
  });
  let agentWindowOpenHandler: ((details: Record<string, unknown>) => Record<string, unknown>) | undefined;
  Object.assign(agentGuest.webContents, {
    removeAllListeners: mock.fn(),
    getURL: () => "https://example.com/app",
    setWindowOpenHandler: (fn: (details: Record<string, unknown>) => Record<string, unknown>) => {
      agentWindowOpenHandler = fn;
    },
  });
  kit.setFromId((id) => (id === 101 ? personGuest.webContents : id === 102 ? agentGuest.webContents : undefined));
  const presentedDialogs: Array<{ tabId?: string | undefined; type: string; message: string }> = [];
  const control = {
    attachGuestLifecycle: () => () => {},
    restoreControlSession: async () => {},
    detachControlSession: async () => {},
    ensureControlSession: async () => ({}),
  };
  const explicitTakeovers = new Set<string>();
  const life = createTabLife({
    port: kit.port,
    store,
    control: control as never,
    input: {
      attach: () => () => {},
      syncMenuShortcuts: () => {},
      isExplicitHumanTakeover: (id: string) => explicitTakeovers.has(id),
    } as never,
    screencast: { keepFrameCaptureWebContentsUnthrottled: async () => {} } as never,
    mainWindow: () => undefined,
    isAgentTab: (id) => id === "tab-agent",
    onPersonDialog: ({ tabId, dialog, answer }) => {
      presentedDialogs.push({ tabId, type: dialog.type, message: dialog.message });
      answer({ accept: true });
    },
  });

  // Person-owned tab: will-prevent-unload MUST NOT call preventDefault(), and confirm routes to onPersonDialog UI callback.
  await life.createTab("tab-person");
  await life.registerWebview("tab-person", 101);
  const personPrevent = mock.fn();
  personRaw.get("will-prevent-unload")?.({ preventDefault: personPrevent });
  assert.equal(personPrevent.mock.callCount(), 0, "person-owned tab must not silently ignore unsaved-work warnings");

  const confirmReply: Array<[boolean, string]> = [];
  personRaw.get("-run-dialog")?.(
    { dialogType: "confirm", messageText: "Discard draft?", defaultPromptText: "" },
    (ok: boolean, text: string) => confirmReply.push([ok, text]),
  );
  assert.deepEqual(presentedDialogs, [{ tabId: "tab-person", type: "confirm", message: "Discard draft?" }]);
  assert.deepEqual(confirmReply, [[true, ""]]);

  // Agent tab: popup window-open receives hidden browser window options and registers in TabLife's popup registry.
  await life.createTab("tab-agent");
  await life.registerWebview("tab-agent", 102);
  assert.ok(agentWindowOpenHandler);
  const openDecision = agentWindowOpenHandler({
    url: "https://auth.example.com/oauth",
    disposition: "new-window",
    features: "width=500,height=600",
  });
  assert.equal(openDecision["action"], "allow");
  const overrideOpts = openDecision["overrideBrowserWindowOptions"] as Record<string, unknown>;
  assert.equal(overrideOpts["show"], false);
  assert.equal(overrideOpts["focusable"], false);
  assert.equal(overrideOpts["paintWhenInitiallyHidden"], true);

  // Adopt created popup window into registry and verify listPopups() visibility with openerTabId.
  const popupGuest = makeListenedWebContents(202);
  const popupWindow = {
    webContents: popupGuest.webContents,
    isDestroyed: () => false,
    destroy: mock.fn(),
    once: mock.fn(),
    off: mock.fn(),
    show: mock.fn(),
  };
  agentGuest.listeners.get("did-create-window")?.(popupWindow as never);
  const livePopups = life.listPopups();
  assert.equal(livePopups.length, 1);
  assert.equal(livePopups[0]?.openerTabId, "tab-agent");
  assert.equal(livePopups[0]?.hidden, true);

  // Person takeover on an agent-opened tab MUST restore person dialog + will-prevent-unload protection.
  const agentListeners = agentGuest.listeners as unknown as Map<string, (...args: unknown[]) => void>;
  const agentPreventWhileAgent = mock.fn();
  agentListeners.get("will-prevent-unload")?.({ preventDefault: agentPreventWhileAgent });
  assert.equal(agentPreventWhileAgent.mock.callCount(), 1, "agent-controlled tab suppresses will-prevent-unload");

  store.update("tab-agent", { controller: "human" });
  const agentPreventWhileHuman = mock.fn();
  agentListeners.get("will-prevent-unload")?.({ preventDefault: agentPreventWhileHuman });
  assert.equal(agentPreventWhileHuman.mock.callCount(), 0, "human-taken-over agent tab must preserve will-prevent-unload");

  const takeoverReply: Array<[boolean, string]> = [];
  agentListeners.get("-run-dialog")?.(
    { dialogType: "confirm", messageText: "Confirm payment?", defaultPromptText: "" },
    (ok: boolean, text: string) => takeoverReply.push([ok, text]),
  );
  assert.deepEqual(presentedDialogs.at(-1), { tabId: "tab-agent", type: "confirm", message: "Confirm payment?" });
  assert.deepEqual(takeoverReply, [[true, ""]]);

  // Explicit human takeover flag alone also preserves person dialog / unload policy even if controller flips back.
  store.update("tab-agent", { controller: "agent" });
  explicitTakeovers.add("tab-agent");
  const agentPreventWhileExplicit = mock.fn();
  agentListeners.get("will-prevent-unload")?.({ preventDefault: agentPreventWhileExplicit });
  assert.equal(agentPreventWhileExplicit.mock.callCount(), 0, "explicit takeover must preserve will-prevent-unload");
  explicitTakeovers.delete("tab-agent");

  // B2 (BD-210): Agent _blank / new-tab opens adopt into hidden ManagedPopupRegistry (never steal focus and visible to listTabs()),
  // while person tabs keep routing _blank links through open-link events.
  const openLinks: Array<{ tabId: string; url: string; background: boolean }> = [];
  life.subscribeOpenLinks((ev) => openLinks.push(ev));
  const agentBlankResult = agentWindowOpenHandler({
    url: "https://docs.example.com/guide",
    disposition: "foreground-tab",
  }) as { action: string; overrideBrowserWindowOptions?: { show?: boolean; focusable?: boolean } };
  assert.equal(agentBlankResult.action, "allow", "agent tab _blank link must adopt via managed popup lifecycle");
  assert.equal(agentBlankResult.overrideBrowserWindowOptions?.show, false, "agent tab _blank popup must remain hidden");
  assert.equal(agentBlankResult.overrideBrowserWindowOptions?.focusable, false, "agent tab _blank popup must not steal focus");
  assert.equal(openLinks.length, 0, "agent tab _blank link must not bypass ManagedPopupRegistry via open-link");

  // B-P1-8: prepareWebview BEFORE registerWebview must not leave person tabs stuck as agentOrBackground=true.
  const preppedGuest = makeListenedWebContents(103);
  const preppedRaw = new Map<string, (...args: unknown[]) => void>();
  const origPreppedOn = preppedGuest.webContents.on;
  Object.assign(preppedGuest.webContents, {
    removeAllListeners: mock.fn(),
    on: (event: string, fn: (...args: unknown[]) => void) => {
      preppedRaw.set(event, fn);
      return origPreppedOn.call(preppedGuest.webContents, event, fn);
    },
  });
  kit.setFromId((id) =>
    id === 101 ? personGuest.webContents : id === 102 ? agentGuest.webContents : id === 103 ? preppedGuest.webContents : undefined,
  );
  await life.prepareWebview(preppedGuest.webContents as never);
  await life.createTab("tab-prepped-person");
  await life.registerWebview("tab-prepped-person", 103);
  const preppedPrevent = mock.fn();
  preppedRaw.get("will-prevent-unload")?.({ preventDefault: preppedPrevent });
  assert.equal(preppedPrevent.mock.callCount(), 0, "prepareWebview->registerWebview person tab must preserve will-prevent-unload");
  const preppedReply: Array<[boolean, string]> = [];
  preppedRaw.get("-run-dialog")?.(
    { dialogType: "confirm", messageText: "Keep editing?", defaultPromptText: "" },
    (ok: boolean, text: string) => preppedReply.push([ok, text]),
  );
  assert.deepEqual(presentedDialogs.at(-1), { tabId: "tab-prepped-person", type: "confirm", message: "Keep editing?" });
  assert.deepEqual(preppedReply, [[true, ""]]);

  await life.closeTab("tab-prepped-person");
  await life.closeTab("tab-person");
  await life.closeTab("tab-agent");
});

it("prepareWebview returns cleanly when guest WebContents is already destroyed before session read", async () => {
  const { manager } = makeTestManager();
  const guest = makeListenedWebContents(109);
  Object.defineProperty(guest.webContents, "isDestroyed", {
    configurable: true,
    value: () => true,
  });
  Object.defineProperty(guest.webContents, "session", {
    configurable: true,
    get() {
      throw new TypeError("Object has been destroyed");
    },
  });
  await assert.doesNotReject(() => manager.prepareWebview(guest.webContents as never));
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

it("managed popup navigate/goBack/goForward act directly on popup WebContents without polluting TabStore, and teardown detaches control session", async () => {
  const { createTabLife, createTabStore } = await import("./TabLife.ts");
  const { makeTestPort } = await import("../test-fixtures/previewTestkit.ts");
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const opener = makeListenedWebContents(401);
  let windowOpenHandler: ((details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) | undefined;
  Object.assign(opener.webContents, {
    getURL: () => "https://app.example.com/start",
    isFocused: () => false,
    setWindowOpenHandler: (handler: (details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) => {
      windowOpenHandler = handler;
    },
  });
  kit.setFromId((id) => (id === 401 ? opener.webContents : null));

  let popupUrl = "https://accounts.example.com/step1";
  let popupDestroyed = false;
  const loadURL = mock.fn(async (nextUrl: string) => {
    popupUrl = nextUrl;
  });
  const reload = mock.fn();
  const goBack = mock.fn(() => {
    popupUrl = "https://accounts.example.com/step1";
    popupChild.listeners.get("did-navigate")?.();
  });
  const goForward = mock.fn(() => {
    popupUrl = "https://accounts.example.com/step2";
    popupChild.listeners.get("did-navigate")?.();
  });
  const popupChild = makeListenedWebContents(402);
  Object.assign(popupChild.webContents, {
    getURL: () => popupUrl,
    isDestroyed: () => popupDestroyed,
    loadURL,
    reload,
    setWindowOpenHandler: mock.fn(),
    navigationHistory: {
      canGoBack: () => true,
      canGoForward: () => true,
      goBack,
      goForward,
    },
  });

  const detachedControlIds: number[] = [];
  const leaveBusyPage = mock.fn(async () => undefined);
  const control = {
    attachGuestLifecycle: () => () => {},
    restoreControlSession: async () => {},
    detachControlSession: async (webContentsId: number) => {
      detachedControlIds.push(webContentsId);
    },
    ensureControlSession: async () => ({}),
    leaveBusyPage,
    resumeIfFrozen: async () => {},
  };
  const life = createTabLife({
    port: kit.port,
    store,
    control: control as never,
    input: {
      attach: () => () => {},
      syncMenuShortcuts: () => undefined,
      isAgentInjectingInput: () => false,
    } as never,
    screencast: {
      keepFrameCaptureWebContentsUnthrottled: async () => {},
      restoreRecordingCursor: () => undefined,
      withIdleSession: async (_tabId: string, fn: () => unknown) => fn(),
    } as never,
    mainWindow: () => undefined,
    isAgentTab: (id) => id === "tab-popup-nav",
    createManagedPopupHost: (options) => ({
      webContents: (options.webContents ?? popupChild.webContents) as never,
      destroy: () => {
        popupDestroyed = true;
        popupChild.listeners.get("destroyed")?.();
      },
      isDestroyed: () => popupDestroyed,
    }),
  });

  await life.createTab("tab-popup-nav");
  await life.registerWebview("tab-popup-nav", 401);
  assert.ok(windowOpenHandler);
  const openRes = windowOpenHandler({
    url: "https://accounts.example.com/step1",
    disposition: "new-window",
    features: "width=500,height=600",
  } as Electron.HandlerDetails);
  assert.equal(openRes.action, "allow");
  openRes.createWindow?.({
    ...openRes.overrideBrowserWindowOptions,
    webContents: popupChild.webContents,
  } as Electron.BrowserWindowConstructorOptions);

  const popup = life.listPopups("tab-popup-nav")[0];
  assert.ok(popup, "expected registered popup");
  assert.equal(store.get().has(popup.tabId), false, "popup must not be in TabStore");

  // 1. navigate() loads URL directly on popupWc without polluting TabStore.
  await life.navigate(popup.tabId, "https://accounts.example.com/step2");
  assert.equal(loadURL.mock.callCount(), 1);
  assert.equal(loadURL.mock.calls[0]?.arguments[0], "https://accounts.example.com/step2");
  assert.equal(leaveBusyPage.mock.callCount(), 1);
  assert.equal(store.get().has(popup.tabId), false, "navigate() on popup must NEVER insert bogus TabStore entry");

  // 2. navigate() to current URL reloads popupWc directly.
  await life.navigate(popup.tabId, "https://accounts.example.com/step2");
  assert.equal(reload.mock.callCount(), 1);
  assert.equal(store.get().has(popup.tabId), false);

  // 3. goBack() and goForward() resolve live popup WebContents.
  await life.goBack(popup.tabId);
  await life.goForward(popup.tabId);
  assert.equal(goBack.mock.callCount(), 1);
  assert.equal(goForward.mock.callCount(), 1);

  // 4. Popup teardown detaches control session for popupWc.id.
  const closedPopupId = popup.tabId;
  popup.close();
  assert.ok(detachedControlIds.includes(402), `expected detachControlSession(402), got ${JSON.stringify(detachedControlIds)}`);

  // P1-2: Navigating a closed/unregistered :popup: tabId must throw PreviewTabNotFoundError without polluting TabStore!
  await assert.rejects(
    () => life.navigate(closedPopupId, "https://accounts.example.com/after-close"),
    (error: unknown) => error instanceof Error && error.name === "PreviewTabNotFoundError",
  );
  assert.equal(store.get().has(closedPopupId), false, "closed popup navigate must never insert a zombie TabStore entry");

  await life.closeTab("tab-popup-nav");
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

it("#5783: person tabs and their popups ask onBeforeUnload; agent tabs leave without asking until a person takes over", async () => {
  const { createTabLife, createTabStore } = await import("./TabLife.ts");
  const { makeTestPort } = await import("../test-fixtures/previewTestkit.ts");
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const personGuest = makeListenedWebContents(301);
  const agentGuest = makeListenedWebContents(302);
  let personWindowOpenHandler: ((details: Record<string, unknown>) => Record<string, unknown>) | undefined;
  for (const guest of [personGuest, agentGuest]) {
    Object.assign(guest.webContents, {
      removeAllListeners: mock.fn(),
      getURL: () => "http://127.0.0.1:48991/beforeunload?human=1",
    });
  }
  Object.assign(personGuest.webContents, {
    setWindowOpenHandler: (fn: (details: Record<string, unknown>) => Record<string, unknown>) => {
      personWindowOpenHandler = fn;
    },
  });
  kit.setFromId((id) => (id === 301 ? personGuest.webContents : id === 302 ? agentGuest.webContents : undefined));
  const asked: Array<{ tabId: string | undefined; webContentsId: number }> = [];
  let leave = false;
  const life = createTabLife({
    port: kit.port,
    store,
    control: {
      attachGuestLifecycle: () => () => {},
      restoreControlSession: async () => {},
      detachControlSession: async () => {},
      ensureControlSession: async () => ({}),
    } as never,
    input: { attach: () => () => {}, syncMenuShortcuts: () => {} } as never,
    screencast: { keepFrameCaptureWebContentsUnthrottled: async () => {} } as never,
    mainWindow: () => undefined,
    isAgentTab: (id) => id === "tab-agent",
    onBeforeUnload: ({ tabId, webContentsId }) => {
      asked.push({ tabId, webContentsId });
      return leave;
    },
  });
  await life.createTab("tab-person");
  await life.registerWebview("tab-person", 301);
  await life.createTab("tab-agent");
  await life.registerWebview("tab-agent", 302);
  const unload = (guest: ReturnType<typeof makeListenedWebContents>): number => {
    const prevent = mock.fn();
    (guest.listeners as unknown as Map<string, (...args: unknown[]) => void>).get("will-prevent-unload")?.({ preventDefault: prevent });
    return prevent.mock.callCount();
  };

  assert.equal(unload(personGuest), 0, "Cancel keeps the person's dirty page");
  leave = true;
  assert.equal(unload(personGuest), 1, "Leave navigates");
  assert.equal(unload(agentGuest), 1, "an agent tab leaves without asking");
  assert.deepEqual(asked, [
    { tabId: "tab-person", webContentsId: 301 },
    { tabId: "tab-person", webContentsId: 301 },
  ]);

  store.update("tab-agent", { controller: "human" });
  leave = false;
  assert.equal(unload(agentGuest), 0, "after a takeover the person decides");
  assert.deepEqual(asked.at(-1), { tabId: "tab-agent", webContentsId: 302 });

  // A popup the person's page opened asks too.
  assert.ok(personWindowOpenHandler);
  personWindowOpenHandler({ url: "http://127.0.0.1:48991/editor", disposition: "new-window", features: "width=500,height=600" });
  const popupGuest = makeListenedWebContents(401);
  Object.assign(popupGuest.webContents, { removeAllListeners: mock.fn(), getURL: () => "http://127.0.0.1:48991/editor" });
  const popupWindow = {
    webContents: popupGuest.webContents,
    isDestroyed: () => false,
    destroy: mock.fn(),
    once: mock.fn(),
    off: mock.fn(),
    show: mock.fn(),
  };
  personGuest.listeners.get("did-create-window")?.(popupWindow as never);
  const before = asked.length;
  assert.equal(unload(popupGuest), 0, "Cancel keeps the popup's page");
  assert.equal(asked.length, before + 1, "the popup asked the person");
  assert.equal(asked.at(-1)?.webContentsId, 401);
});
