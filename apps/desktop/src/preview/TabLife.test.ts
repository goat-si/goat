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
