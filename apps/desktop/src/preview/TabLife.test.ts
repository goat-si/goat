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
